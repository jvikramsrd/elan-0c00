# Sending this work to the projects that maintain it

Three projects could take a part of this. This is the order that makes sense,
from the most useful and most likely to succeed to the least.

| Step | Where | What | Chance |
|---|---|---|---|
| 1 | libfprint | Report that an old reply can unlock the computer | good, others work on it too |
| 2 | libfprint | Fixes for `0c00` in the open driver request | good |
| 3 | Linux | Ask if a kernel driver is wanted at all | low, but a clear answer |
| 4 | Linux | Send the driver | only if step 3 says yes |
| 5 | libfprint | The part that talks to `/dev/elanfp` | only after step 4 |

## Step 1 and 2: libfprint

libfprint is the library that Linux uses for fingerprint readers. Everyone with
this reader would get support from there without installing anything.

- [Request 330](https://gitlab.freedesktop.org/libfprint/libfprint/-/merge_requests/330)
  by Davide Depau adds these readers. It is open and still being discussed.
- [Request 724](https://gitlab.freedesktop.org/libfprint/libfprint/-/merge_requests/724)
  is for the related `0c5e`. It already clears old replies before a scan.

What to post in request 330:

1. The problem: a reply left over from a scan that was cancelled or crashed is
   taken as the answer to the next one. On `0c00`, an old enroll touch reads as
   a match of the person who unlocked last.
2. How to repeat it, and the fix: tell the reader to stop, then read until it is
   silent, before each scan. `Reader::clear` and `Reader::stop_wait` in
   [`driver/elanfp.rs`](../driver/elanfp.rs) do this.
3. What is different on `0c00`, from [PROTOCOL.md](PROTOCOL.md).
4. That AI tools helped, and what you tested yourself on your own reader.

The older fixes for that driver are under the tag
[`research-archive`](https://github.com/jvikramsrd/elan-0c00/tree/research-archive/patches).

## Step 3: ask the Linux developers first

Expect these objections, and have an answer:

| Objection | Answer |
|---|---|
| Fingerprint readers are handled in libfprint, not in the kernel. | True, and it stays there for others. Only the kernel can stop the reader when the program that uses it is killed, and keep every other program away from it. |
| A new `/dev` file for one reader has to be kept for ever. | The weakest point. Offer to make it general for readers that match by themselves. |
| It calls C functions for USB from Rust. | Linux has no safe Rust functions for USB transfers yet. Offer to write those first. |
| Only one person can test it. | True. Leave out `0c4c` unless someone with that reader tests it. |

A short mail is enough. Send it as plain text to `linux-usb@vger.kernel.org`,
with a copy to `rust-for-linux@vger.kernel.org`:

    Subject: [RFC] Kernel driver for ELAN match-on-chip fingerprint readers?

    Hi,

    I have a fingerprint reader (04f3:0c00, HP Pavilion Aero 13) that compares
    fingers itself and only reports which stored finger matched.

    Its replies do not say which command they answer, and a wait for a finger
    goes on after the program that started it has died, even across a USB
    reset. An old reply can therefore pass as a match. libfprint can clear old
    replies, but it cannot stop the reader when it is killed, or keep other
    programs with access to the USB device away.

    I wrote a small Rust driver that runs whole operations in the kernel and
    offers them to fprintd as /dev/elanfp. It works on my laptop with fprintd,
    PAM and SELinux. It was written with the help of AI tools; I tested it on
    my own reader and in a VM with a simulated one.

    Would you consider such a driver, or should this stay in libfprint? If it
    is of interest, is an interface for this one family acceptable, or should
    it be general?

    Code: https://github.com/jvikramsrd/elan-0c00

    Thanks,
    Jyothi Vikrama Simha Reddy Dirisinapu

## Step 4: send the driver

Only after a positive answer. Before that:

- [ ] Read every line of the driver until you can explain it. You sign for it,
      and the reviewers will ask you, not a tool.
- [ ] Add an `Assisted-by:` line at the end of the commit message. Linux
      [asks for it](https://docs.kernel.org/process/coding-assistants.html) when
      AI helped. It is not a co-author line: you stay the only author.
- [ ] Add your `Signed-off-by:` line yourself (`git am -s` below does it). It is
      your [legal statement](https://docs.kernel.org/process/submitting-patches.html#sign-your-work-the-developer-s-certificate-of-origin)
      that you may give the code away, so the patch here leaves it out.
- [ ] Say in the mail which parts AI wrote and
      [how you tested them](https://docs.kernel.org/process/generated-content.html).
- [ ] Reserve the number `0xE7` in `Documentation/userspace-api/ioctl/ioctl-number.rst`
      (`linux/make-patches.sh` adds this automatically when given a Linux tree;
      it was free in Linux 7.4).
- [ ] Include `Documentation/ABI/testing/dev-elanfp` and `driver/Kconfig`
      (both generated automatically by `linux/make-patches.sh`).
- [ ] Build and test on the `usb-next` branch of
      `git.kernel.org/pub/scm/linux/kernel/git/gregkh/usb.git`. The patch here is
      for 7.3; `linux/make-patches.sh` with a newer tree makes one that fits it.

Then, in that tree:

    git am -s /path/to/linux/0001-usb-misc-add-ELAN-fingerprint-reader-driver.patch
    git commit --amend          # add the Assisted-by line
    ./scripts/checkpatch.pl --strict -g HEAD
    ./scripts/get_maintainer.pl -g HEAD~1..HEAD
    git send-email --to=... --cc=... -1

`get_maintainer.pl` prints who to send it to. Answer each comment in the same
thread, and send the next version as `[PATCH v2]` with a list of what changed.
Expect weeks, and several versions.

## Step 5: libfprint again

libfprint cannot take [`libfprint/elanfp.c`](../libfprint/elanfp.c) before Linux
has the driver, as `/dev/elanfp` could still change.
