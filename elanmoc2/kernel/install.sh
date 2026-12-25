#!/bin/sh
# SPDX-License-Identifier: LGPL-2.1-or-later
# Installs the elanfp kernel driver on Fedora and connects fprintd to it.
# Changes no packaged file. Undo with uninstall.sh.
#
#   sudo ./install.sh LIBFPRINT_SO    (a libfprint built with the elanfp patch)
set -eu

[ $# -eq 1 ] && [ -f "$1" ] || { echo "usage: $0 LIBFPRINT_SO" >&2; exit 2; }
[ "$(id -u)" = 0 ] || { echo "run this with sudo" >&2; exit 1; }
here=$(cd "$(dirname "$0")" && pwd)
library=$(realpath "$1")
version=$(sed -n 's/^PACKAGE_VERSION="\(.*\)"/\1/p' "$here/dkms.conf")

for command in dkms semodule restorecon /usr/bin/rustc; do
  command -v "$command" >/dev/null || {
    echo "$command is missing: sudo dnf install dkms rust kernel-devel policycoreutils" >&2
    exit 1
  }
done
strings -a "$library" 2>/dev/null | grep -q /dev/elanfp || grep -q /dev/elanfp "$library" || {
  echo "$library does not know /dev/elanfp" >&2
  exit 1
}

# SELinux, before the module: DKMS may load it as soon as it is built, and
# /dev/elanfp gets its type when it appears.
if selinuxenabled 2>/dev/null; then
  semodule -i "$here/system/elanfp.cil"
fi

# Kernel module, built again by DKMS for every new kernel
source=/usr/src/elanfp-$version
systemctl stop fprintd.service 2>/dev/null || true
if [ -e "/var/lib/dkms/elanfp/$version" ]; then
  modprobe -r elanfp 2>/dev/null || true
  dkms remove "elanfp/$version" --all >/dev/null
fi
rm -rf "$source"
mkdir "$source"
for file in elanfp.rs code.rs proto.rs session.rs elanfp.h Makefile dkms.conf; do
  install -m 644 "$here/$file" "$source/$file"
done
dkms install "elanfp/$version"

# fprintd
install -D -m 755 "$library" /usr/local/lib64/elanfp/libfprint-2.so.2.0.0
install -D -m 644 "$here/system/fprintd.conf" /etc/systemd/system/fprintd.service.d/elanfp.conf
if selinuxenabled 2>/dev/null; then
  restorecon -RF /usr/local/lib64/elanfp /etc/systemd/system/fprintd.service.d
fi
systemctl daemon-reload

modprobe elanfp || {
  echo "The module was built but not loaded." >&2
  if mokutil --sb-state 2>/dev/null | grep -q enabled; then
    echo "Secure Boot is on. Enroll the key that DKMS signs with, then restart:" >&2
    echo "  sudo mokutil --import /var/lib/dkms/mok.pub" >&2
  fi
  exit 1
}
udevadm settle || true
if [ -e /dev/elanfp ]; then
  if selinuxenabled 2>/dev/null; then
    restorecon -F /dev/elanfp
  fi
  echo "Done: /dev/elanfp is ready. Enroll a finger with: fprintd-enroll"
else
  echo "The driver is loaded, but there is no reader that it supports."
fi
