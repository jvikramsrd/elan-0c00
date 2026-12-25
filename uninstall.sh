#!/bin/sh
# SPDX-License-Identifier: LGPL-2.1-or-later
# Takes back everything that install.sh did. Fingers stay on the reader and
# in /var/lib/fprint.
set -u

[ "$(id -u)" = 0 ] || { echo "run this with sudo" >&2; exit 1; }

systemctl stop fprintd.service 2>/dev/null
modprobe -r elanfp 2>/dev/null
for version in /var/lib/dkms/elanfp/[0-9]*; do
  [ ! -d "$version" ] || dkms remove "elanfp/${version##*/}" --all
done
rm -rf /usr/src/elanfp-[0-9]* /usr/local/lib64/elanfp
rm -f /etc/systemd/system/fprintd.service.d/elanfp.conf
rmdir /etc/systemd/system/fprintd.service.d 2>/dev/null
semodule -l 2>/dev/null | grep -qx elanfp && semodule -r elanfp
systemctl daemon-reload
if [ -d /sys/module/elanfp ]; then
  echo "The driver is removed, but in use until you restart."
else
  echo "The driver is removed."
fi
