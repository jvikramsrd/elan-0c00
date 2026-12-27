#!/bin/sh
# SPDX-License-Identifier: LGPL-2.1-or-later
# Installs the fingerprint driver on Fedora. Changes no file of Fedora's own.
# Undo with uninstall.sh. Run libfprint/build.sh first.
#
#   sudo ./install.sh [LIBFPRINT_SO]
set -eu

here=$(cd "$(dirname "$0")" && pwd)
library=${1:-$here/build/libfprint-2.so.2.0.0}
[ "$(id -u)" = 0 ] || { echo "run this with sudo" >&2; exit 1; }
[ -f "$library" ] || { echo "$library is missing: run libfprint/build.sh first" >&2; exit 2; }
for command in dkms semodule restorecon /usr/bin/rustc; do
  command -v "$command" >/dev/null || {
    echo "$command is missing: sudo dnf install dkms rust kernel-devel policycoreutils" >&2
    exit 1
  }
done
grep -q /dev/elanfp "$library" || {
  echo "$library was built without libfprint/libfprint-1.94.100.patch" >&2
  exit 1
}
version=$(sed -n 's/^PACKAGE_VERSION="\(.*\)"/\1/p' "$here/driver/dkms.conf")
[ -n "$version" ]

# SELinux, before the driver: DKMS may load it as soon as it is built, and
# /dev/elanfp gets its label when it appears.
if selinuxenabled 2>/dev/null; then
  semodule -i "$here/system/elanfp.cil"
fi

# fprintd, before the driver: DKMS can take minutes, and a restart in the middle
# must not leave the new driver with an old library.
systemctl stop fprintd.service 2>/dev/null || true
install -D -m 755 "$library" /usr/local/lib64/elanfp/libfprint-2.so.2.0.0
install -D -m 644 "$here/system/fprintd.conf" /etc/systemd/system/fprintd.service.d/elanfp.conf
if selinuxenabled 2>/dev/null; then
  restorecon -RF /usr/local/lib64/elanfp /etc/systemd/system/fprintd.service.d
fi
systemctl daemon-reload

# The driver. DKMS builds it again for every new kernel. Older versions go, or
# DKMS would go on building them too.
source=/usr/src/elanfp-$version
files="elanfp.rs code.rs proto.rs session.rs elanfp.h Makefile dkms.conf"

# True if DKMS already has exactly this driver, and no other version of it.
up_to_date() {
  [ "$(echo /var/lib/dkms/elanfp/[0-9]*)" = "/var/lib/dkms/elanfp/$version" ] || return 1
  dkms status "elanfp/$version" -k "$(uname -r)" | grep -q ': installed$' || return 1
  for file in $files; do
    cmp -s "$here/driver/$file" "$source/$file" || return 1
  done
}

# Not modprobe -r, which needs the file of the module to be there still
rmmod elanfp 2>/dev/null || true
old_in_use=
if up_to_date; then
  echo "The driver is already up to date."
else
  echo "Building the driver. This can take several minutes: don't restart until it says Done."
  [ ! -d /sys/module/elanfp ] || old_in_use=1
  for old in /var/lib/dkms/elanfp/[0-9]*; do
    [ ! -d "$old" ] || dkms remove "elanfp/${old##*/}" --all >/dev/null
  done
  rm -rf /usr/src/elanfp-[0-9]*
  mkdir "$source"
  for file in $files; do
    install -m 644 "$here/driver/$file" "$source/$file"
  done
  dkms install "elanfp/$version"
fi

modprobe elanfp || {
  echo "The driver was built but not loaded." >&2
  if mokutil --sb-state 2>/dev/null | grep -q enabled; then
    echo "Secure Boot is on. Register the key that DKMS signs with, then restart:" >&2
    echo "  sudo mokutil --import /var/lib/dkms/mok.pub" >&2
  fi
  exit 1
}
udevadm settle || true
if [ -n "$old_in_use" ]; then
  echo "An older version of the driver is still in use. Restart to change over."
elif [ -e /dev/elanfp ]; then
  if selinuxenabled 2>/dev/null; then
    restorecon -F /dev/elanfp
  fi
  echo "Done. Add a finger with: fprintd-enroll"
else
  echo "The driver is loaded, but found no reader that it supports."
  echo "'journalctl -k -g elanfp' says if it ignored one."
fi
