#!/bin/sh
# SPDX-License-Identifier: LGPL-2.1-or-later
# Writes the patches from the sources here, so that there is only one copy of
# the code to look after.
#
#   make-patches.sh LINUX_TREE LIBFPRINT_TREE    (both unchanged, any git state)
set -eu
here=$(cd "$(dirname "$0")" && pwd)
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
commit
mkdir -p drivers/usb/misc/elanfp include/uapi/linux
for file in elanfp code proto session; do cp "$here/$file.rs" drivers/usb/misc/elanfp/; done
rustfmt --edition 2021 --config-path /dev/null drivers/usb/misc/elanfp/elanfp.rs
cp "$here/elanfp.h" include/uapi/linux/
printf '# SPDX-License-Identifier: GPL-2.0\nobj-$(CONFIG_USB_ELANFP) += elanfp.o\n' > drivers/usb/misc/elanfp/Makefile
printf 'obj-$(CONFIG_USB_ELANFP)\t\t+= elanfp/\n' >> drivers/usb/misc/Makefile
cat >> drivers/usb/misc/Kconfig <<'K'

config USB_ELANFP
	tristate "ELAN match-on-chip fingerprint reader"
	depends on RUST && USB = y
	help
	  Say Y or M here for the ELAN fingerprint readers with the USB IDs
	  04f3:0c00, 04f3:0c4c and 04f3:0c5e, which store and compare
	  fingerprints themselves. The driver runs enroll, identify and
	  delete on the reader and offers them to root as /dev/elanfp. It
	  needs a libfprint that knows this file.

	  To compile this driver as a module, choose M here: the module
	  will be called elanfp.
K
cat > entry <<'K'
ELAN MATCH-ON-CHIP FINGERPRINT READER DRIVER
M:	Jyothi Vikrama Simha Reddy Dirisinapu <jvikramsrd@gmail.com>
L:	linux-usb@vger.kernel.org
S:	Maintained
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
{ cat "$here/linux.patch.txt"; git diff --cached --stat --summary; echo; git diff --cached; } \
  > "$here/0001-usb-misc-add-ELAN-fingerprint-reader-driver.patch"

mkdir "$work/libfprint"
cd "$work/libfprint"
git init -q .
files="data/autosuspend.hwdb libfprint/fprint-list-udev-hwdb.c libfprint/meson.build meson.build"
for file in $files; do install -D "$libfprint/$file" "$file"; done
commit
git apply --include='data/*' --include='*/fprint-list-udev-hwdb.c' "$here/../libfprint/meson.patch"
sed -i "/^    'elanmoc' : files/a\\    'elanmoc2' : files('drivers/elanmoc2/elanfp.c')," libfprint/meson.build
sed -i "/^    'elanmoc': {},/a\\    'elanmoc2': {}," meson.build
mkdir -p libfprint/drivers/elanmoc2
cp "$here/libfprint/elanfp.c" "$here/elanfp.h" libfprint/drivers/elanmoc2/
git add -A
git diff --cached > "$here/libfprint/libfprint-elanfp.patch"
