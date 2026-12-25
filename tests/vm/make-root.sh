#!/bin/bash
# SPDX-License-Identifier: LGPL-2.1-or-later
# Makes root.img and swap.img for run.sh: a Fedora with the kernel that this
# computer runs. Needs podman and mkfs.ext4, no root. Takes about 2 GB.
#
#   make-root.sh DIR
set -eu
mkdir -p "$1"
dir=$(realpath "$1")
kernel=$(uname -r); version=${kernel%.*}; arch=$(uname -m)
# From Fedora's archive, as the mirrors only keep the newest kernel
archive=https://kojipkgs.fedoraproject.org/packages/kernel/${version%-*}/${version#*-}/$arch
packages=
for part in core modules-core modules modules-extra modules-internal devel; do
  packages+=" $archive/kernel-$part-$kernel.rpm"
done
release=$(rpm -E %fedora)
name=elanfp-vm-root-$$
trap 'podman rm -f -t 0 "$name" >/dev/null 2>&1' EXIT

podman run -d --name "$name" "registry.fedoraproject.org/fedora:$release" sleep infinity >/dev/null
podman exec "$name" bash -euc "
  dnf -y -q install --setopt=install_weak_deps=False \
    systemd systemd-udev dbus-broker polkit sudo util-linux kmod procps-ng passwd authselect \
    selinux-policy-targeted policycoreutils libselinux \
    fprintd fprintd-pam pamtester libfprint python3-gobject \
    dkms rust gcc make binutils openssl mokutil elfutils-libelf-devel attr \
    $packages >/tmp/dnf.log 2>&1 || { tail -20 /tmp/dnf.log; exit 1; }
  dnf -q clean all
  authselect select local with-fingerprint --force >/dev/null
  useradd -m -G wheel owner
  useradd -m guest
  echo '/dev/vda / ext4 defaults 0 0' > /etc/fstab
  systemctl mask systemd-firstboot.service 2>/dev/null
  ls /usr/lib/modules/$kernel/kernel/drivers/usb/usbip/vhci-hcd.ko*
"
rm -f "$dir"/{root,swap,labelled,installed,run}.img
truncate -s 4G "$dir/root.img"
truncate -s 1G "$dir/swap.img"
mkswap -q "$dir/swap.img"
# With the container's marks still there systemd would not start SELinux.
podman unshare bash -euc '
  root=$(podman mount "$1")
  rm -f "$root/run/.containerenv" "$root/.dockerenv"
  mkfs.ext4 -q -F -d "$root" "$2/root.img"
  podman umount "$1" >/dev/null
' - "$name" "$dir"
echo "made $dir/root.img"
