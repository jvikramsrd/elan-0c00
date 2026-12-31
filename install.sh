#!/bin/sh
# SPDX-License-Identifier: LGPL-2.1-or-later
# Installs the elanfp Linux kernel driver via Kbuild without DKMS or any
# package manager. Loads the optional SELinux policy if SELinux is enabled.
# Undo with uninstall.sh.
#
#   sudo ./install.sh                            kernel driver (+ SELinux if enabled)
#   sudo ./install.sh --with-fprintd [SO_PATH]   also install libfprint/fprintd override
#   sudo ./install.sh SO_PATH                    same as --with-fprintd SO_PATH
#   sudo ./install.sh --fprintd-only [SO_PATH]   only install libfprint/fprintd override
set -eu

here=$(cd "$(dirname "$0")" && pwd)
mode=kernel
library=""

usage() {
  cat <<'EOF'
Usage:
  sudo ./install.sh                            Install kernel driver (+ SELinux if enabled)
  sudo ./install.sh --with-fprintd [SO_PATH]   Also install libfprint override and fprintd drop-in
  sudo ./install.sh SO_PATH                    Same as --with-fprintd SO_PATH
  sudo ./install.sh --fprintd-only [SO_PATH]   Install only libfprint override and fprintd drop-in

Environment variables forwarded to driver/Makefile (Kbuild):
  KERNEL, KDIR, LLVM, RUSTC, INSTALL_MOD_PATH, INSTALL_MOD_DIR,
  PREFIX, DESTDIR, SIGN_KEY, SIGN_CERT, SIGN_HASH, KBUILD_SIGN_PIN
EOF
}

while [ "$#" -gt 0 ]; do
  case "$1" in
    -h|--help)
      usage
      exit 0
      ;;
    --with-fprintd)
      mode=with-fprintd
      shift
      if [ "$#" -gt 0 ]; then
        library=$1
        shift
      fi
      ;;
    --fprintd-only)
      mode=fprintd-only
      shift
      if [ "$#" -gt 0 ]; then
        library=$1
        shift
      fi
      ;;
    --)
      shift
      if [ "$#" -gt 0 ]; then
        mode=with-fprintd
        library=$1
        shift
      fi
      ;;
    -*)
      echo "Unknown option: $1" >&2
      usage >&2
      exit 1
      ;;
    *)
      if [ -z "$library" ]; then
        mode=with-fprintd
        library=$1
        shift
      else
        echo "Unexpected argument: $1" >&2
        usage >&2
        exit 1
      fi
      ;;
  esac
done

[ "$(id -u)" = 0 ] || { echo "run this with sudo" >&2; exit 1; }

if [ "$mode" != "kernel" ]; then
  [ -n "$library" ] || library=$here/build/libfprint-2.so.2.0.0
  [ -f "$library" ] || { echo "$library is missing: run libfprint/build.sh first" >&2; exit 2; }
  LC_ALL=C grep -aq /dev/elanfp "$library" || {
    echo "$library was built without libfprint/libfprint-1.94.100.patch" >&2
    exit 1
  }
fi

if [ "$mode" != "fprintd-only" ] && selinuxenabled 2>/dev/null; then
  for command in semodule restorecon; do
    command -v "$command" >/dev/null 2>&1 || {
      echo "$command is missing (required when SELinux is enabled)." >&2
      exit 1
    }
  done
fi

tmpdir=$(mktemp -d)
cleanup() {
  rm -rf "$tmpdir"
}
trap cleanup EXIT
trap 'exit 130' INT TERM

find_system_libfprint() {
  for daemon in /usr/libexec/fprintd /usr/lib/fprintd/fprintd /usr/lib64/fprintd/fprintd /usr/sbin/fprintd; do
    [ -x "$daemon" ] || continue
    path=$(ldd "$daemon" 2>/dev/null | awk '/libfprint-2\.so\.2/ { print $3; exit }')
    if [ -n "$path" ] && [ -e "$path" ]; then
      readlink -f "$path"
      return 0
    fi
  done
  for candidate in /usr/lib64/libfprint-2.so.2 /usr/lib/*-linux-gnu*/libfprint-2.so.2 /usr/lib/libfprint-2.so.2; do
    if [ -e "$candidate" ]; then
      readlink -f "$candidate"
      return 0
    fi
  done
  return 1
}

install_fprintd() {
  # Only a systemd drop-in can give fprintd, and only it, another libfprint.
  [ -d /run/systemd/system ] || {
    echo "The fprintd override needs systemd. The driver itself works without it." >&2
    exit 1
  }
  system_lib=$(find_system_libfprint) || {
    echo "Could not find the system libfprint-2.so.2: install fprintd / libfprint first" >&2
    exit 1
  }
  case "$system_lib" in
    /usr/lib64/*) install_dir=/usr/local/lib64/elanfp ;;
    *)
      if [ -d /usr/local/lib64 ]; then
        install_dir=/usr/local/lib64/elanfp
      else
        install_dir=/usr/local/lib/elanfp
      fi
      ;;
  esac
  installed_lib=$install_dir/libfprint-2.so.2.0.0

  systemctl stop fprintd.service 2>/dev/null || true
  install -D -m 755 "$library" "$installed_lib"
  awk -v src="$installed_lib" -v dst="$system_lib" '
    /^BindReadOnlyPaths=/ { print "BindReadOnlyPaths=" src ":" dst; next }
    { print }
  ' "$here/system/fprintd.conf" > "$tmpdir/fprintd.conf"
  install -D -m 644 "$tmpdir/fprintd.conf" /etc/systemd/system/fprintd.service.d/elanfp.conf
  if selinuxenabled 2>/dev/null && command -v restorecon >/dev/null 2>&1; then
    restorecon -RF "$install_dir" /etc/systemd/system/fprintd.service.d
  fi
  systemctl daemon-reload
}

# SELinux policy goes in before the driver so /dev/elanfp receives
# elanfp_device_t via devtmpfs type transition on creation.
if [ "$mode" != "fprintd-only" ] && selinuxenabled 2>/dev/null; then
  semodule -i "$here/system/elanfp.cil"
fi

# Install optional fprintd override before replacing the kernel module so a
# daemon restart cannot pair the new kernel interface with an old library.
if [ "$mode" != "kernel" ]; then
  install_fprintd
fi

if [ "$mode" = "fprintd-only" ]; then
  echo "Done. Optional libfprint/fprintd override installed."
  exit 0
fi

# Stage driver sources in a writable temp directory so install.sh works on
# read-only mounts and never leaves root-owned build artifacts in the repo.
mkdir -p "$tmpdir/driver"
for file in Kbuild Kconfig Makefile elanfp.rs code.rs proto.rs session.rs elanfp.h; do
  install -m 644 "$here/driver/$file" "$tmpdir/driver/$file"
done

target_kernel=${KERNEL:-$(uname -r)}
if [ -n "${KDIR:-}" ] && [ -r "$KDIR/include/config/kernel.release" ]; then
  target_kernel=$(cat "$KDIR/include/config/kernel.release")
fi

echo "Building and installing elanfp kernel module via Kbuild..."
make -C "$tmpdir/driver" install

# Earlier versions of this script used DKMS, which would go on building the old
# driver for every new kernel.
if [ -z "${INSTALL_MOD_PATH:-}" ] && command -v dkms >/dev/null 2>&1; then
  for old in /var/lib/dkms/elanfp/[0-9]*; do
    [ ! -d "$old" ] || dkms remove "elanfp/${old##*/}" --all
  done
fi

if [ "$target_kernel" != "$(uname -r)" ] || [ -n "${INSTALL_MOD_PATH:-}" ]; then
  echo "Done. Installed elanfp for kernel $target_kernel."
  exit 0
fi

# Only now, so that a failed build leaves the old driver at work. fprintd may
# have come back during the build.
if [ "$mode" != "kernel" ]; then
  systemctl stop fprintd.service 2>/dev/null || true
fi
old_in_use=
rmmod elanfp 2>/dev/null || true
[ ! -d /sys/module/elanfp ] || old_in_use=1

modprobe elanfp || {
  echo "The driver was built and installed, but could not be loaded." >&2
  sb_on=
  if command -v mokutil >/dev/null 2>&1 && mokutil --sb-state 2>/dev/null | grep -qi enabled; then
    sb_on=1
  else
    for sbvar in /sys/firmware/efi/efivars/SecureBoot-*; do
      [ -r "$sbvar" ] || continue
      if [ "$(od -An -t u1 -j 4 -N 1 "$sbvar" 2>/dev/null | tr -d ' ')" = "1" ]; then
        sb_on=1
        break
      fi
    done
  fi
  if [ -n "$sb_on" ]; then
    echo "Secure Boot is enabled. Sign the module using the kernel's scripts/sign-file" >&2
    echo "(see Documentation/admin-guide/module-signing.rst):" >&2
    echo "  sudo SIGN_KEY=/path/to/MOK.priv SIGN_CERT=/path/to/MOK.der ./install.sh" >&2
    echo "If the certificate is not enrolled yet, import it and reboot:" >&2
    echo "  sudo mokutil --import /path/to/MOK.der" >&2
  fi
  exit 1
}

udevadm settle 2>/dev/null || true
if [ -e /dev/elanfp ] && selinuxenabled 2>/dev/null; then
  restorecon -F /dev/elanfp
fi

if [ -n "$old_in_use" ]; then
  echo "Done. An older version of the driver is still in use; restart to switch over."
elif [ -e /dev/elanfp ]; then
  if [ "$mode" = "with-fprintd" ]; then
    echo "Done. Add a finger with: fprintd-enroll"
  else
    echo "Done. /dev/elanfp is ready."
  fi
else
  echo "Done. The driver is loaded, but found no supported reader."
  echo "'journalctl -k -g elanfp' or 'dmesg | grep elanfp' says if it ignored one."
fi
