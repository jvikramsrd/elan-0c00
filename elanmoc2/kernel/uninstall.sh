#!/bin/sh
# SPDX-License-Identifier: LGPL-2.1-or-later
# Takes back everything that install.sh did. Fingers stay on the reader and
# in /var/lib/fprint.
set -u

[ "$(id -u)" = 0 ] || { echo "run this with sudo" >&2; exit 1; }
here=$(cd "$(dirname "$0")" && pwd)
version=$(sed -n 's/^PACKAGE_VERSION="\(.*\)"/\1/p' "$here/dkms.conf")

systemctl stop fprintd.service 2>/dev/null
modprobe -r elanfp 2>/dev/null
dkms remove "elanfp/$version" --all
rm -rf "/usr/src/elanfp-$version" /usr/local/lib64/elanfp
rm -f /etc/systemd/system/fprintd.service.d/elanfp.conf
rmdir /etc/systemd/system/fprintd.service.d 2>/dev/null
semodule -l 2>/dev/null | grep -qx elanfp && semodule -r elanfp
systemctl daemon-reload
echo "elanfp is removed."
