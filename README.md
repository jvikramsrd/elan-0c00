# Linux driver for ELAN fingerprint readers

A Linux kernel driver, written in Rust, for ELAN match-on-chip fingerprint
readers that Linux does not support by itself. It exposes `/dev/elanfp` through
standard Linux Kbuild (out-of-tree or in-tree), with optional SELinux policy and
`libfprint` / `fprintd` integration for `sudo`, lock screens, and other PAM
consumers.

## Is it for my reader?

Run `lsusb | grep 04f3` and compare the number:

| Reader | State |
|---|---|
| `04f3:0c00` | Works on a real reader (HP Pavilion Aero 13): add a finger, unlock `sudo`, restart, sleep |
| `04f3:0c4c` | Not tried on a real reader. Checked against a recording of one, and a simulated reader |

Other ELAN readers are not supported. Many of them already work in Linux
without this driver.

## How it works

    sudo, lock screen
      -> PAM              Linux's login system
      -> fprintd          keeps track of whose finger is whose
      -> libfprint        optional addition from libfprint/
      -> /dev/elanfp      character device exposed by this kernel driver
      -> elanfp.ko        Rust Linux kernel module (driver/)
      -> the reader

Linux desktop programs never ask a kernel driver for a fingerprint directly.
They ask PAM, and PAM asks `fprintd`, which uses `libfprint`. The kernel driver
itself has no dependency on `libfprint`, `fprintd`, `systemd`, DKMS, or any
distribution package manager.

The reader compares fingers itself. No picture of your finger reaches the
computer.

## Requirements

Follow the official Linux kernel documentation for external modules and Rust:

- [Building External Modules](https://docs.kernel.org/kbuild/modules.html)
- [Rust Quick Start](https://docs.kernel.org/rust/quick-start.html)
- [Kernel Module Signing](https://docs.kernel.org/admin-guide/module-signing.html)

You need:

- Linux 7.3 or 7.4 build tree or headers with `CONFIG_RUST=y` and `CONFIG_USB=y`
  (kernels older than 7.3 lack safe `miscdevice` unload handling via `.owner`).
  The Rust side of the kernel changes often, so a newer one may need changes here.
- The very `rustc` that built the kernel, and its C toolchain (`gcc`, or `clang`
  with `LLVM=1` — the Makefile auto-detects `CONFIG_CC_IS_CLANG=y`). It also
  finds a `rustc` with a version in its name, and says which one is needed if
  none fits. A `rustc` from rustup does not work with a distribution's kernel.
- GNU `make` and `kmod` (`modprobe`, `rmmod`, `depmod`).

It does not matter which distribution you use, only what its kernel offers. This
says whether yours will do:

    uname -r                                                       # 7.3 or 7.4
    grep -E '^CONFIG_(RUST|USB)=' /lib/modules/$(uname -r)/build/.config   # both =y
    ls /lib/modules/$(uname -r)/build/rust/libkernel.rmeta         # exists

`make` checks the same and says what is missing. As of December 2026:

| Distribution | Kernel | What to install |
|---|---|---|
| Fedora 45 | 7.3.11 | `sudo dnf install make gcc rust kernel-devel` |
| Arch Linux | 7.3.11 | `sudo pacman -S --needed make gcc rust linux-headers` |
| Ubuntu 26.10 | 7.3.0 | `sudo apt install make gcc linux-headers-$(uname -r) linux-lib-rust-$(uname -r) rustc-1.97` |
| Debian sid | 7.3.11 | Does not work with Debian's own kernel, see below |

The driver was built on the first three with their own kernel and compiler. Other
distributions work the same way if their kernel passes the check above.

If your kernel lacks one of these, no driver written in Rust can be added to it.
Debian's has USB as a module (`CONFIG_USB=m`), which leaves out the Rust side of
USB, and comes without the Rust library. Use a kernel that has them, or build one. The optional `fprintd` part also
needs systemd. Systems that keep `/usr` read-only, such as Fedora Silverblue and
NixOS, need the module built into their image instead.

## Build and install (out-of-tree Kbuild)

Build and install purely with Kbuild (no DKMS, no package manager):

    make
    sudo make install
    sudo make load

Or invoke Kbuild directly against the kernel build directory:

    make -C /lib/modules/$(uname -r)/build M=$PWD/driver modules
    sudo make -C /lib/modules/$(uname -r)/build M=$PWD/driver INSTALL_MOD_DIR=updates modules_install
    sudo depmod -a

Useful targets and variables:

| Command | Effect |
|---|---|
| `make KDIR=/path/to/linux/build` | Build against a custom kernel build tree |
| `make KERNEL=7.3.x` | Build for `/lib/modules/7.3.x/build` |
| `make LLVM=1` | Force Clang/LLVM toolchain (auto-detected when `CONFIG_CC_IS_CLANG=y`) |
| `make RUSTC=/path/to/rustc` | Select a specific `rustc` binary |
| `sudo make install INSTALL_MOD_PATH=/staging DESTDIR=/staging` | Stage module and UAPI header |
| `make rust-analyzer` | Generate `driver/rust-project.json` via Kbuild |
| `make check-uapi` | Compile-check `driver/elanfp.h` in strict C90 and verify struct sizes |
| `make test` | Run userspace protocol unit tests |
| `sudo make uninstall` | Unload (if loaded) and remove installed module and header |

Convenience wrappers (still pure Kbuild, no DKMS, no package managers):

    sudo ./install.sh          # kernel module + SELinux policy (if SELinux is enabled)
    sudo ./uninstall.sh        # undo everything installed by install.sh

Rebuild and reinstall whenever you upgrade your kernel. If you installed an
earlier version, which used DKMS, `install.sh` and `uninstall.sh` take it out of
DKMS; you can then delete what is left of it, `/usr/src/elanfp-*`.

- **Adding the first finger erases all fingers stored on an `0c00`**, including
  those enrolled from Windows.
- Your password keeps working.
- No distribution-owned file is modified.

## Module signing (Secure Boot)

When Secure Boot is enabled, Linux only loads modules signed by a trusted key.
Sign `elanfp.ko` directly using the kernel's `scripts/sign-file` tool (see
[Documentation/admin-guide/module-signing.rst](https://docs.kernel.org/admin-guide/module-signing.html)):

    make
    make sign SIGN_KEY=/path/to/MOK.priv SIGN_CERT=/path/to/MOK.der
    sudo make install SIGN_KEY=/path/to/MOK.priv SIGN_CERT=/path/to/MOK.der

Or via the wrapper:

    sudo SIGN_KEY=/path/to/MOK.priv SIGN_CERT=/path/to/MOK.der ./install.sh

`SIGN_HASH` defaults to `sha256`, and `KBUILD_SIGN_PIN` is honored if your key
is passphrase-protected. If the certificate is not enrolled yet:

    sudo mokutil --import /path/to/MOK.der

Reboot and confirm enrollment in MOK Manager.

## In-tree kernel build

To integrate the driver directly into a Linux 7.3 source tree:

    git am -s linux/0001-usb-misc-add-ELAN-fingerprint-reader-driver.patch

Or regenerate the patch against your Linux and `libfprint` trees with
`linux/make-patches.sh LINUX_TREE LIBFPRINT_TREE`, which copies
`driver/Kconfig`, `docs/ABI/testing/dev-elanfp`, and reserves ioctl magic
`0xE7` in `Documentation/userspace-api/ioctl/ioctl-number.rst`.

Enable `CONFIG_USB_ELANFP=m` (module) or `CONFIG_USB_ELANFP=y` (built-in) in
kernel configuration (`depends on RUST && USB = y`).

## Optional: SELinux policy

The SELinux policy is kept in `system/elanfp.cil` and is decoupled from building
the kernel module. On SELinux-enforcing systems, load it before loading
`elanfp` so `/dev/elanfp` receives `elanfp_device_t` via devtmpfs transition:

    sudo make install-selinux
    sudo make uninstall-selinux

`sudo ./install.sh` applies and removes this policy automatically when SELinux
is enabled.

## Optional: desktop login (`libfprint` / `fprintd`)

If you want `fprintd`, `sudo`, and your lock screen to use `/dev/elanfp`, build
the patched `libfprint` (requires `git`, `meson`, `ninja`, and `libfprint`'s
build dependencies) and install the optional override:

    libfprint/build.sh
    sudo make install-fprintd
    fprintd-enroll

Or install kernel driver, SELinux policy (if enabled), and the `libfprint`
override together:

    sudo ./install.sh build/libfprint-2.so.2.0.0

Remove only the optional userspace override with `sudo make uninstall-fprintd`,
or everything with `sudo ./uninstall.sh`.

- `fprintd` uses the locally built `libfprint` via a systemd read-only bind
  mount drop-in (`/etc/systemd/system/fprintd.service.d/elanfp.conf`). Rebuild
  and reinstall it after upgrading your system's `libfprint`.

## Security

How it fits in with the protections that Linux already has:

| Protection | What it does here |
|---|---|
| File permissions | Only root can open `/dev/elanfp`, one program at a time |
| SELinux | Labeled `elanfp_device_t` (a `device_node` type) at creation via a devtmpfs transition; among ordinary confined services, only `fprintd` may use it |
| systemd | `fprintd` stays confined, and gains access to `/dev/elanfp` only |
| polkit | Adding a finger asks for your password |
| PAM | Unchanged. After a few wrong fingers it asks for the password |
| Secure Boot | Signed with `scripts/sign-file`, see above |

What the driver itself does:

- **Programs cannot control the reader.** They can only ask for whole tasks such
  as "check a finger". The driver does the rest.
- **Old answers are thrown away.** The reader does not say which question it
  answers. An answer left over from an earlier scan could look like a match, so
  the driver stops the reader and empties it before each scan. If that fails,
  the scan fails.
- **A crash leaves nothing behind.** When the program using the reader dies, the
  kernel stops the reader.
- **Readers on outside ports are ignored**, also behind a hub or a dock, as a
  fake one could claim any match. If your computer marks its own reader wrongly,
  `modprobe elanfp allow_external=1` turns this off.
- **When in doubt, no.** Anything unexpected counts as "no match".

Do not add a udev rule that gives your user access to the reader. Any program
you run could then add another finger under your name.

### What it cannot protect against

- Someone who opens the computer and replaces the reader.
- A fake reader, on a computer that does not mark its outside ports. To see
  what yours says, run `cat /sys/bus/usb/devices/*/removable`. `removable`
  should appear for something plugged in from outside. If it says `unknown`,
  the driver cannot tell. A fake reader would still need the random label that
  was saved when you added your finger.
- Someone who is root already.
- A good copy of your finger. That is up to the reader.

## Good to know

- A mistake in a kernel driver can crash the computer. It has not happened so
  far, but save your work before you try it.
- The kernel marks itself as "tainted" for out-of-tree modules unless built
  in-tree via `linux/0001-usb-misc-add-ELAN-fingerprint-reader-driver.patch`.

## What is in here

| Path | Content |
|---|---|
| `Makefile` | Top-level Kbuild, test, UAPI check, and optional SELinux/`fprintd` targets |
| `driver/Kbuild` | Kbuild module definition (`obj-m := elanfp.o`) |
| `driver/Kconfig` | In-tree kernel configuration entry (`CONFIG_USB_ELANFP`) |
| `driver/Makefile` | Out-of-tree Kbuild wrapper and native `scripts/sign-file` support |
| `driver/` | Rust kernel driver (`elanfp.rs`, `code.rs`, `proto.rs`, `session.rs`) and UAPI header (`elanfp.h`) |
| `docs/ABI/testing/dev-elanfp` | Kernel ABI documentation for `/dev/elanfp` |
| `libfprint/` | Optional `libfprint` integration |
| `system/` | Optional SELinux CIL policy (`elanfp.cil`) and systemd drop-in (`fprintd.conf`) |
| `linux/` | In-tree Linux 7.3 patch and generator script |
| `tests/` | Protocol unit tests and QEMU VM test harness |
| `docs/PROTOCOL.md` | The commands that the reader understands |
| `docs/SUBMITTING.md` | How to offer this to Linux and `libfprint` |

The notes, tools and logs from working out how the reader works, and the fixes
for an older driver, are under the tag
[`research-archive`](https://github.com/jvikramsrd/elan-0c00/tree/research-archive).

## Tests

    make test
    make check-uapi
    make rustfmtcheck

`make test` checks the protocol state machine and wire encoding. The whole
driver is tested in a virtual machine with a simulated reader, so that a mistake
cannot crash your computer (needs podman, qemu and about 6 GB of disk):

    tests/vm/make-root.sh DIR
    tests/vm/run.sh DIR build/libfprint-2.so.2.0.0 install
    tests/vm/run.sh DIR build/libfprint-2.so.2.0.0 "driver 0c00"
    tests/vm/run.sh DIR build/libfprint-2.so.2.0.0 "driver 0c4c"
    tests/vm/run.sh DIR build/libfprint-2.so.2.0.0 system

They include attacks: leftover answers, killed programs, unplugging, fake
readers and thousands of random requests.

## Credits and license

Davide Depau worked out how these readers communicate and wrote the first driver
([libfprint merge request 330](https://gitlab.freedesktop.org/libfprint/libfprint/-/merge_requests/330)).
This driver is a separate one based on that work.

LGPL-2.1-or-later, see [COPYING](COPYING).
