# elanmoc2

Rust driver for ELAN match-on-chip fingerprint readers, for login, `sudo` and
the lock screen through fprintd and PAM. It comes in two forms that share the
same protocol code:

- **a kernel driver**, `kernel/`, which keeps the reader away from every other
  program and offers it to fprintd as `/dev/elanfp`
- **a libfprint driver** in user space, `libfprint/`, which needs no kernel module

| USB ID | State |
|---|---|
| 04f3:0c00 | kernel driver tested on the reader: enroll, verify and `sudo`; libfprint-only driver tested with a simulated reader |
| 04f3:0c4c | replays a recording of the real device byte for byte; simulated reader |
| 04f3:0c5e | from published source only |

**The kernel driver has had one short test on a real `0c00`** (Fedora 45, kernel
7.3.10): enroll, two matches, two refused fingers and `sudo`. Attacks, crashes
and unplugging are tested in a virtual machine with a simulated reader.

## Layout

- `crates/core`: the protocol as a state machine. No I/O, no allocation, no `unsafe`, no dependencies.
- `crates/ffi`: C interface to the core, for libfprint.
- `crates/cli`: `elanfp`, which talks to the reader without libfprint.
- `libfprint/`: the libfprint driver around the core, and `integrate.sh` to add both to a libfprint source tree.
- `kernel/`: the kernel driver `elanfp.rs`, its interface `elanfp.h`, the libfprint side of it, SELinux and systemd rules, install scripts and patches.
- `packaging/build-rpm.sh`: builds Fedora's libfprint package with the driver.
- `PROTOCOL.md`: what is known about the protocol, and how.

## Kernel driver

    login, sudo, lock screen -> PAM (pam_fprintd) -> fprintd (polkit, SELinux)
        -> libfprint -> /dev/elanfp -> elanfp kernel driver -> reader

PAM does not talk to kernel drivers, so fprintd and libfprint stay in between,
and libfprint needs a small driver that knows `/dev/elanfp`. What each part adds:

- The kernel runs whole operations. No program can send the reader a command of
  its own or see its replies, and raw USB access to it is refused as busy.
- `/dev/elanfp` is for root only, and for one program at a time.
- If the program crashes or is killed, the kernel stops the reader.
- SELinux gives the file a type of its own, which only fprintd may use among
  the confined services. fprintd's systemd sandbox gets this one device more.
- DKMS builds the module again for each new kernel and signs it.

### Install on Fedora

Fedora's kernel supports Rust modules. Other distributions work if theirs has
`CONFIG_RUST=y`, but `install.sh` is only tested on Fedora 45.

    sudo dnf install dkms rust kernel-devel policycoreutils git meson
    sudo dnf builddep libfprint
    git clone --branch v1.94.100 --depth 1 https://gitlab.freedesktop.org/libfprint/libfprint.git
    git -C libfprint apply "$PWD/kernel/libfprint/libfprint-elanfp.patch"
    meson setup build libfprint --buildtype=release -Ddoc=false -Dgtk-examples=false -Dudev_rules=disabled -Dudev_hwdb=disabled
    ninja -C build
    sudo kernel/install.sh build/libfprint/libfprint-2.so.2.0.0
    fprintd-enroll

This changes no packaged file: only fprintd sees the new library. Undo it all
with `sudo kernel/uninstall.sh`. The password keeps working in any case.

With **Secure Boot** the kernel only loads signed modules. Enroll the key that
DKMS made, restart, and confirm it on the blue screen:

    sudo mokutil --import /var/lib/dkms/mok.pub

This step is not tested.

### Patches

- `kernel/0001-usb-misc-add-ELAN-fingerprint-reader-driver.patch` adds the
  driver to Linux 7.3 as `CONFIG_USB_ELANFP`.
- `kernel/libfprint/libfprint-elanfp.patch` is for libfprint 1.94.100.

`kernel/make-patches.sh` writes both from the sources here.

### What to know first

- A bug in a kernel driver can crash the computer; one in the libfprint driver
  only crashes fprintd.
- A new kernel needs a new build. DKMS does that, but a kernel with a changed
  Rust interface can break it until the driver is updated.
- The module marks the kernel as tainted, as every module from outside does.
- The reader does not go to sleep while idle, and is set up again after the
  computer was suspended. Suspending is not tested.
- fprintd runs with a library that Fedora does not update. Build it again when
  Fedora updates libfprint.

## Try the reader directly

    cargo build --release
    sudo systemctl stop fprintd
    sudo target/release/elanfp -v probe

`probe`, `list` and `identify` change nothing on the reader. `selftest` guides
you through a test with three fingers, and `audit` through attacks with two.
Both need an empty reader and remove what they stored.

## Install the libfprint driver on Fedora

This is the one without a kernel module. Do not install both.

    dnf download --source libfprint
    sudo dnf builddep ./libfprint-*.src.rpm && sudo dnf install cargo rpm-build
    packaging/build-rpm.sh ./libfprint-*.src.rpm dist
    sudo dnf install dist/libfprint-1.94.100-1.fc45.elanmoc2.1.x86_64.rpm
    sudo systemctl restart fprintd
    fprintd-enroll

A newer libfprint from Fedora replaces this build; build again after one. To
go back: `sudo dnf distro-sync libfprint`.

## Tests

    cargo test                          # protocol: two recordings, faults, random replies
    tests/run-simulated.sh BUILD_DIR    # real libfprint, simulated USB reader

The second needs umockdev and a libfprint build with the driver.

The kernel driver is tested in a virtual machine, so that the computer's own
kernel stays out of it. The reader is simulated on a virtual USB port:

    tests/vm/make-root.sh DIR
    tests/vm/run.sh DIR LIBFPRINT_SO install
    tests/vm/run.sh DIR LIBFPRINT_SO "driver 0c00"
    tests/vm/run.sh DIR LIBFPRINT_SO system

## Security

What both drivers do so that only the right finger unlocks:

- Before each login or enrollment it tells the reader to stop any earlier wait,
  and before every touch it reads until the reader is silent. Otherwise a reply
  left by a crashed or cancelled scan could pass as a match.
- A match needs a slot number and a label from this very session, each of the
  exact expected size and with a success status.
- When in doubt it fails, and the password is asked for instead.
- Deleting is checked by counting the templates again.

Every attack found is a test (`test_attack_*` in `tests/simulated_device.py`);
`elanfp audit` tries the ones that depend on the reader on a real one.

Keep the reader root-only. A udev rule such as `TAG+="uaccess"` or a wider
`MODE` lets any program you run store another finger under your label. fprintd
does not need one.

## Limits

- The reader is trusted: this protocol has no authentication, so a device that
  imitates it could claim a match. libfprint's other match-on-chip drivers for
  this kind of reader work the same way.
- **fprintd erases an 0c00 before the first enrollment**, that is, whenever no
  fingerprint is saved on this computer. It does so for every reader that
  cannot list its prints. Fingers enrolled in Windows are lost then.
- `wipe` and libfprint's "clear storage" also remove fingers enrolled by
  another system. Nothing else in the driver erases the chip.
- An 0c00 cannot list its prints, so the driver does not offer that there.

## Credits

Davide Depau worked out the protocol from the Windows driver and published a
prototype and a C driver
([libfprint merge request 330](https://gitlab.freedesktop.org/libfprint/libfprint/-/merge_requests/330)).
This is a separate implementation based on that work. LGPL-2.1-or-later.
