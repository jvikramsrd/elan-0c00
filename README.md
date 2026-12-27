# Linux driver for ELAN fingerprint readers

A Linux kernel driver, written in Rust, for ELAN fingerprint readers that
Linux does not support by itself. It makes the reader work for `sudo`, the lock
screen and everything else that uses fingerprints on Linux.

## Is it for my reader?

Run `lsusb | grep 04f3` and compare the number:

| Reader | State |
|---|---|
| `04f3:0c00` | Works on a real reader (HP Pavilion Aero 13): add a finger, unlock `sudo`, restart, sleep |
| `04f3:0c4c` | Not tried on a real reader. Checked against a recording of one, and a simulated reader |

Other ELAN readers are not supported. Many of them already work in Linux
without this; install `fprintd` and try.

## How it works

    sudo, lock screen
      -> PAM              Linux's login system
      -> fprintd          keeps track of whose finger is whose
      -> libfprint        with a small addition from this repository
      -> /dev/elanfp
      -> this driver      in the kernel
      -> the reader

Linux programs never ask a kernel driver for a fingerprint directly. They ask
PAM, and PAM asks fprintd. That is why the driver needs a small addition to
libfprint, the library that fprintd uses.

The reader compares fingers itself. No picture of your finger reaches the
computer.

## Install on Fedora

You need Fedora 45 or newer with its standard kernel.

    sudo dnf install dkms rust kernel-devel policycoreutils git meson
    sudo dnf builddep libfprint
    libfprint/build.sh
    sudo ./install.sh
    fprintd-enroll

- **Adding the first finger erases all fingers stored on an `0c00`**, also those
  from Windows.
- Your password keeps working.
- Building the driver can take several minutes. If a restart gets in the way, run
  `sudo ./install.sh` again.
- No file of Fedora's own is changed. `sudo ./uninstall.sh` removes everything.
- The driver is built again by itself for each new kernel.
- Fedora's login screen after a restart asks for the password only.

If Secure Boot is on, Linux only loads drivers that are signed with a key it
knows. Register the key that was made during the install, restart, and confirm
it on the blue screen (not tested):

    sudo mokutil --import /var/lib/dkms/mok.pub

## Security

How it fits in with the protections that Linux already has:

| Protection | What it does here |
|---|---|
| File permissions | Only root can open `/dev/elanfp`, one program at a time |
| SELinux | Of the restricted system services, only fprintd may use it |
| systemd | fprintd stays locked in, and gets access to this one device more |
| polkit | Adding a finger asks for your password |
| PAM | Unchanged. After a few wrong fingers it asks for the password |
| Secure Boot | The driver is signed, see above |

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
- fprintd uses the libfprint built here, which Fedora does not update. Run
  `libfprint/build.sh` and `install.sh` again when Fedora updates libfprint.
- The kernel marks itself as "tainted". It does so for every driver that does
  not come with it.

## What is in here

| Folder | Content |
|---|---|
| `driver/` | The kernel driver |
| `libfprint/` | The addition to libfprint |
| `system/` | Rules for SELinux and systemd |
| `linux/` | The driver as a patch for Linux 7.3 |
| `tests/` | Tests of the driver |
| `docs/PROTOCOL.md` | The commands that the reader understands |
| `docs/SUBMITTING.md` | How to offer this to Linux and libfprint |

The notes, tools and logs from working out how the reader works, and the fixes
for an older driver, are under the tag
[`research-archive`](https://github.com/jvikramsrd/elan-0c00/tree/research-archive).

## Tests

    cd tests/protocol && cargo test

checks the part that talks to the reader. The whole driver is tested in a
virtual machine with a simulated reader, so that a mistake cannot crash your
computer. It needs podman, qemu and about 6 GB of disk:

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
