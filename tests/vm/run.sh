#!/bin/bash
# SPDX-License-Identifier: LGPL-2.1-or-later
# Boots a VM and runs guest.sh in it. The host's kernel is not touched.
#
#   run.sh DIR LIBFPRINT_SO install          first, and after every change
#   run.sh DIR LIBFPRINT_SO "driver 0c00"    then these, in any order
#   run.sh DIR LIBFPRINT_SO "driver 0c4c"
#   run.sh DIR LIBFPRINT_SO system
#   run.sh DIR LIBFPRINT_SO "repeat 0c00 5"  to look for hangs and races
#
# DIR holds root.img, a Fedora with the kernel, fprintd and pamtester,
# and swap.img; make-root.sh makes both.
# VM_KERNEL_OPTIONS adds kernel options, for example memory checks:
# VM_KERNEL_OPTIONS="slab_debug=FZPU page_poison=1 kfence.sample_interval=1"
# On a slow computer, elanfp_test.slow=5 there gives the tests five times as long;
# raise VM_TIMEOUT too.
set -eu
dir=$(realpath "$1"); library=$(realpath "$2"); what=$3
here=$(cd "$(dirname "$0")" && pwd)
project=$(cd "$here/../.." && pwd)
kernel=${KERNEL_IMAGE:-/boot/vmlinuz-$(uname -r)}

boot() { # DISK KERNEL_OPTIONS
  # The VM is the first to go if the computer runs out of memory.
  systemd-run --user --scope --quiet -p MemoryMax=${VM_MEMORY_MAX:-900M} \
    choom -n 1000 -- timeout "${VM_TIMEOUT:-280}" qemu-system-x86_64 -enable-kvm -cpu host -smp 4 -m "${VM_MEMORY:-704}" \
    -display none -no-reboot -nic none \
    -device virtio-balloon,free-page-reporting=on \
    -drive "file=$1,if=virtio,format=raw,cache=unsafe" \
    -drive "file=$dir/share.img,if=virtio,format=raw,readonly=on" \
    -drive "file=$dir/swap.img,if=virtio,format=raw,cache=unsafe" \
    -serial "file:$dir/console.log" -serial "file:$dir/result.log" \
    -kernel "$kernel" \
    -append "root=/dev/vda rw console=ttyS0 panic=-1 oops=panic systemd.show_status=0 ${VM_KERNEL_OPTIONS:-} $2"
}

share=$(mktemp -d)
trap 'rm -rf "$share"' EXIT
mkdir -p "$share/tests" "$share/lib"
cp -r "$project"/{Makefile,driver,system,install.sh,uninstall.sh} "$share/"
cp -r "$here"/{guest_test.py,libfprint_test.py,sensor.py,guest.sh,mark-external} "$share/tests/"
cp "$library" "$share/lib-elanfp.so"
cp "$library" "$share/lib/libfprint-2.so.2"
rm -f "$dir/share.img"; truncate -s 64M "$dir/share.img"
mkfs.ext4 -q -F -d "$share" "$dir/share.img"

if [ ! -e "$dir/labelled.img" ] || [ "$dir/root.img" -nt "$dir/labelled.img" ]; then
  cp --reflink=auto "$dir/root.img" "$dir/new.img"
  boot "$dir/new.img" "enforcing=0 systemd.run_success_action=poweroff systemd.run_failure_action=poweroff \"systemd.run=/bin/bash -c 'setfiles -F /etc/selinux/targeted/contexts/files/file_contexts / > /dev/ttyS1 2>&1; sync'\""
  mv "$dir/new.img" "$dir/labelled.img"
fi
base=installed.img
[ "$what" != install ] || base=labelled.img
rm -f "$dir/run.img" "$dir/result.log"
cp --reflink=auto "$dir/$base" "$dir/run.img"
boot "$dir/run.img" "systemd.run_success_action=poweroff systemd.run_failure_action=poweroff \"systemd.run=/bin/bash -c 'mount -o ro /dev/vdb /mnt; exec /bin/bash /mnt/tests/guest.sh $what'\"" ||
  echo "=== the VM did not finish, see console.log" >> "$dir/result.log"
cat "$dir/result.log"
grep -q "=== overall: 0" "$dir/result.log"
if grep -q "=== the VM did not finish" "$dir/result.log"; then exit 1; fi
[ "$what" != install ] || mv "$dir/run.img" "$dir/installed.img"
