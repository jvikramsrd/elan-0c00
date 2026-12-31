#!/bin/sh
# SPDX-License-Identifier: LGPL-2.1-or-later
# Removes what install.sh installed without DKMS or any package manager.
# Fingerprints stay on the reader and in /var/lib/fprint.
set -u

here=$(cd "$(dirname "$0")" && pwd)
mode=all

usage() {
  cat <<'EOF'
Usage:
  sudo ./uninstall.sh                Remove kernel module, header, optional fprintd override, and SELinux policy
  sudo ./uninstall.sh --fprintd-only Remove only the optional libfprint override and fprintd drop-in
EOF
}

while [ "$#" -gt 0 ]; do
  case "$1" in
    -h|--help)
      usage
      exit 0
      ;;
    --fprintd-only)
      mode=fprintd-only
      shift
      ;;
    *)
      echo "Unknown option: $1" >&2
      usage >&2
      exit 1
      ;;
  esac
done

[ "$(id -u)" = 0 ] || { echo "run this with sudo" >&2; exit 1; }

if [ -d /run/systemd/system ]; then
  systemctl stop fprintd.service 2>/dev/null
fi

if [ "$mode" = "all" ]; then
  rmmod elanfp 2>/dev/null
  # From earlier versions of install.sh, which used DKMS
  if command -v dkms >/dev/null 2>&1; then
    for old in /var/lib/dkms/elanfp/[0-9]*; do
      [ ! -d "$old" ] || dkms remove "elanfp/${old##*/}" --all
    done
  fi
  make -C "$here/driver" uninstall
fi

rm -rf /usr/local/lib64/elanfp /usr/local/lib/elanfp
rm -f /etc/systemd/system/fprintd.service.d/elanfp.conf
rmdir /etc/systemd/system/fprintd.service.d 2>/dev/null

if [ "$mode" = "all" ]; then
  if selinuxenabled 2>/dev/null && command -v semodule >/dev/null 2>&1; then
    if semodule -l 2>/dev/null | grep -Eq '^elanfp([[:space:]]|$)'; then
      semodule -r elanfp
    fi
  fi
  if [ -e /dev/elanfp ] && selinuxenabled 2>/dev/null && command -v restorecon >/dev/null 2>&1; then
    restorecon -F /dev/elanfp
  fi
fi

if [ -d /run/systemd/system ]; then
  systemctl daemon-reload
fi

if [ "$mode" = "fprintd-only" ]; then
  echo "The optional libfprint/fprintd override is removed."
elif [ -d /sys/module/elanfp ]; then
  echo "The driver is removed, but in use until you restart."
else
  echo "The driver is removed."
fi
