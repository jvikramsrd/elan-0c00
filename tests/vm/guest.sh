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
  # The reader is there from the start, as in a laptop.
  python3 -c 'import sensor, time; sensor.Sensor().attach(); time.sleep(600)' &
  local reader=$!
  # An older version of the driver, which has to make way
  cp -r /mnt/driver /usr/src/elanfp-0.0.1
  sed -i 's/^PACKAGE_VERSION=.*/PACKAGE_VERSION="0.0.1"/' /usr/src/elanfp-0.0.1/dkms.conf
  LIMIT=150 run "older version" dkms install elanfp/0.0.1
  modprobe elanfp
  LIMIT=150 run "install" /mnt/install.sh /mnt/lib-elanfp.so
  local version
  version=$(sed -n 's/^PACKAGE_VERSION="\(.*\)"/\1/p' /mnt/driver/dkms.conf)
  run "only the new version is left" test "$(ls -d /var/lib/dkms/elanfp/[0-9]* /usr/src/elanfp-*)" = \
    "$(printf '%s\n' "/usr/src/elanfp-$version" "/var/lib/dkms/elanfp/$version" | sort)"
  run "SELinux label" grep -qa elanfp_device_t <(getfattr -n security.selinux --only-values /dev/elanfp 2>/dev/null || stat -c %C /dev/elanfp)
  LIMIT=30 run "install again, nothing to build" bash -c \
    '/mnt/install.sh /mnt/lib-elanfp.so | tee /dev/stderr | grep -q "already up to date" && [ -e /dev/elanfp ]'
  # As after a restart in the middle of an install
  dkms uninstall "elanfp/$version" -k "$(uname -r)" >/dev/null
  LIMIT=150 run "install again after an interruption" bash -c \
    '/mnt/install.sh /mnt/lib-elanfp.so | tee /dev/stderr | grep -q "^Done"'
  run "the reader is back" test -e /dev/elanfp
  modinfo -F signer elanfp | sed 's/^/driver signed by: /'
  kill $reader
}

prepare() {
  modprobe elanfp
  export LD_LIBRARY_PATH=/mnt/lib ELAN_PID=$1
  # The helper goes to where SELinux allows modules to be loaded from.
  local modules
  modules=/lib/modules/$(uname -r)
  cp -r mark-external /run/
  make -s -C "$modules/build" M=/run/mark-external modules >/dev/null
  cp /run/mark-external/mark_external.ko "$modules/extra/"
  restorecon -F "$modules/extra/mark_external.ko"
  depmod
}

driver() {
  prepare "$1"
  run "libfprint on the kernel driver, $1" python3 guest_test.py driver
  run "kernel interface, $1" python3 guest_test.py kernel
}

# Looks for hangs and races: the same tests again and again.
repeat() {
  prepare "$1"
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
  run "uninstall" /mnt/uninstall.sh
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
