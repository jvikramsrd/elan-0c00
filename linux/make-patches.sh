#!/bin/sh
# SPDX-License-Identifier: LGPL-2.1-or-later
# Writes the patches from the sources here, so that there is only one copy of
# the code to look after.
#
#   make-patches.sh LINUX_TREE LIBFPRINT_TREE    (both unchanged, any git state)
set -eu
here=$(cd "$(dirname "$0")/.." && pwd)
linux=$(realpath "$1"); libfprint=$(realpath "$2")
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
commit() { git add -A && git -c user.name=- -c user.email=- commit -qm base; }

mkdir -p "$work/linux/drivers/usb/misc"
cd "$work/linux"
git init -q .
cp "$linux/drivers/usb/misc/Kconfig" "$linux/drivers/usb/misc/Makefile" drivers/usb/misc/
cp "$linux/MAINTAINERS" .
if [ -f "$linux/Documentation/userspace-api/ioctl/ioctl-number.rst" ]; then
  install -D -m 644 "$linux/Documentation/userspace-api/ioctl/ioctl-number.rst" \
    Documentation/userspace-api/ioctl/ioctl-number.rst
fi
commit

mkdir -p drivers/usb/misc/elanfp include/uapi/linux Documentation/ABI/testing
for file in elanfp code proto session; do cp "$here/driver/$file.rs" drivers/usb/misc/elanfp/; done
# The kernel's own copy only has the lines for its own version.
version=$(awk '/^VERSION =/ { v = $3 } /^PATCHLEVEL =/ { print v * 1000 + $3; exit }' "$linux/Makefile")
awk -v new="$([ "$version" -ge 7004 ] && echo 1 || echo 0)" '
  /^ *#\[cfg\(not\(linux_7_4\)\)\]$/ { if (new) getline; next }
  /^ *#\[cfg\(linux_7_4\)\]$/ { if (!new) { getline }; next }
  /SAFETY: It is part of the driver/ && !new { next }
  { print }
' "$here/driver/elanfp.rs" > drivers/usb/misc/elanfp/elanfp.rs
if grep -n linux_7_4 drivers/usb/misc/elanfp/elanfp.rs; then exit 1; fi
cp "$here/driver/elanfp.h" include/uapi/linux/
cp "$here/docs/ABI/testing/dev-elanfp" Documentation/ABI/testing/
printf '# SPDX-License-Identifier: LGPL-2.1+\nobj-$(CONFIG_USB_ELANFP) += elanfp.o\n' > drivers/usb/misc/elanfp/Makefile
printf 'obj-$(CONFIG_USB_ELANFP)\t\t+= elanfp/\n' >> drivers/usb/misc/Makefile
printf '\n' >> drivers/usb/misc/Kconfig
sed '1{/^# SPDX-License-Identifier:/d;}; 2{/^$/d;}' "$here/driver/Kconfig" >> drivers/usb/misc/Kconfig

if [ -f Documentation/userspace-api/ioctl/ioctl-number.rst ]; then
  awk '
    /^0xE5[[:space:]]/ && !done {
      print
      print "0xE7  00-0F  uapi/linux/elanfp.h                                     ELAN match-on-chip fingerprint reader"
      print "                                                                     <mailto:jvikramsrd@gmail.com>"
      done = 1
      next
    }
    { print }
  ' Documentation/userspace-api/ioctl/ioctl-number.rst > ioctl-number.rst.new
  mv ioctl-number.rst.new Documentation/userspace-api/ioctl/ioctl-number.rst
fi

cat > entry <<'K'
ELAN MATCH-ON-CHIP FINGERPRINT READER DRIVER
M:	Jyothi Vikrama Simha Reddy Dirisinapu <jvikramsrd@gmail.com>
L:	linux-usb@vger.kernel.org
S:	Maintained
F:	Documentation/ABI/testing/dev-elanfp
F:	drivers/usb/misc/elanfp/
F:	include/uapi/linux/elanfp.h

K
# Entries are sorted by title.
next=$(awk '/^Maintainers List/ { list = 1 }
  list && /^[A-Z0-9][^:]*$/ && prev == "" && $0 > "ELAN MATCH" && /^E/ { print NR; exit }
  { prev = $0 }' MAINTAINERS)
[ -n "$next" ]
sed -i "$((next - 1))r entry" MAINTAINERS
rm entry
git add -A
{ cat "$here/linux/message.txt"; git diff --cached --stat --summary; echo; git diff --cached; } \
  > "$here/linux/0001-usb-misc-add-ELAN-fingerprint-reader-driver.patch"

mkdir "$work/libfprint"
cd "$work/libfprint"
git init -q .
files="data/autosuspend.hwdb libfprint/fprint-list-udev-hwdb.c libfprint/meson.build meson.build"
for file in $files; do install -D -m 644 "$libfprint/$file" "$file"; done
commit
git apply --include='data/*' --include='*/fprint-list-udev-hwdb.c' "$here/libfprint/device-list.patch"
sed -i "/^    'elanmoc' : files/a\\    'elanmoc2' : files('drivers/elanmoc2/elanfp.c')," libfprint/meson.build
sed -i "/^    'elanmoc': {},/a\\    'elanmoc2': {}," meson.build
mkdir -p libfprint/drivers/elanmoc2
cp "$here/libfprint/elanfp.c" "$here/driver/elanfp.h" libfprint/drivers/elanmoc2/
git add -A
git diff --cached > "$here/libfprint/libfprint-1.94.100.patch"
