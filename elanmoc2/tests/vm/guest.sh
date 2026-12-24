#!/bin/bash
# SPDX-License-Identifier: LGPL-2.1-or-later
# Runs in the test VM. Everything printed here ends up in the host's log.
exec > /dev/ttyS1 2>&1
cd /mnt/tests || exit 1
result=0
# Runs a test. If it takes too long, shows where it and the kernel are stuck.
run() {
  echo "=== $1"
  shift
  local begin=$SECONDS child code task
  "$@" &
  child=$!
  while kill -0 $child 2>/dev/null; do
    sleep 0.2
    if ((SECONDS - begin > ${LIMIT:-60})); then
      echo "--- HANGS"
      for task in /proc/[0-9]*/task/*; do
        grep -qE "^(python3|fprintd|vhci|usb)" "$task/comm" || continue
        echo "$task $(cat "$task/comm"): $(cat "$task/wchan")"
        cat "$task/stack"
      done
      kill -ABRT $child  # Python then shows its own threads
      sleep 1
      kill -KILL $child
      dmesg | tail -20
      break
    fi
  done
  wait $child
  code=$?
  if ((code == 0)); then
    echo "--- ok, $((SECONDS - begin)) s"
  else
    echo "--- FAILED ($code)"
    result=1
  fi
}
export PYTHONFAULTHANDLER=1 NO_COLOR=1 PYTHON_COLORS=0
swapon /dev/vdc
modprobe vhci-hcd || { echo "=== overall: no vhci-hcd"; exit 1; }
echo "$(uname -r), SELinux $(getenforce)"
[ "$(getenforce)" = Enforcing ] || { echo "=== overall: SELinux is not enforcing"; exit 1; }
echo "up for $(cut -d. -f1 /proc/uptime) s"

install() {
  run "install" /mnt/kernel/install.sh /mnt/lib-elanfp.so
  modinfo -F signer elanfp | sed 's/^/module signed by: /'
}

driver() {
  modprobe elanfp
  export LD_LIBRARY_PATH=/mnt/lib ELAN_PID=$1
  run "libfprint on the kernel driver, $1" python3 guest_test.py driver
  run "kernel interface, $1" python3 guest_test.py kernel
}

# Looks for hangs and races: the same tests again and again.
repeat() {
  modprobe elanfp
  export LD_LIBRARY_PATH=/mnt/lib ELAN_PID=$1
  for round in $(seq "$2"); do
    run "round $round, driver" python3 guest_test.py driver
    run "round $round, kernel" python3 guest_test.py kernel
  done
}

system() {
  modprobe elanfp
  systemctl start dbus.socket systemd-logind
  run "whole system" python3 guest_test.py system
  journalctl -b --no-pager -o cat -u fprintd | grep -v "^$" | sort | uniq -c | sort -rn | head -20
  run "uninstall" /mnt/kernel/uninstall.sh
  leftovers=$(ls -d /usr/src/elanfp* /usr/local/lib64/elanfp /etc/systemd/system/fprintd.service.d \
    /var/lib/dkms/elanfp /dev/elanfp 2>/dev/null; semodule -l | grep elanfp; lsmod | grep elanfp;
    find /lib/modules -name 'elanfp*')
  run "nothing left behind" test -z "$leftovers"
  echo "$leftovers"
}

"$@"
echo "=== kernel messages of interest"
dmesg | grep -E "elanfp|BUG:|WARNING:|Oops|refcount|KFENCE: |Poison|Redzone|corrupt|hung task|avc: .denied|Call Trace" |
  sed 's/^\[[^]]*\] //' | sort | uniq -c | sort -rn | head -30
echo "=== overall: $result"
sync
