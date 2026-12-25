# ELAN 04f3:0c00 protocol

The reader ("ELAN:ARM-M4") stores templates and matches on the chip. The host
only ever sees slot numbers, status codes and text labels.

Where each fact comes from:

- **[D]** descriptors read from the 04f3:0c00 in an HP Pavilion Aero 13-be2xxx, firmware 2.83
- **[H]** tests on that same reader, recorded in `tests/protocol/tests/trace_0c00.txt`
- **[T]** the USB recording of a 04f3:0c4c in libfprint merge request 330
- **[P]** source code by Davide Depau: that merge request and the
  [prototype](https://github.com/depau/Elan-Fingerprint-0c4c-PoC) made from Windows captures
- **[?]** unknown, or not yet seen on an 0c00

## USB

Full speed, one vendor-specific interface, four bulk IN/OUT pairs of 64 bytes [D].

| Endpoint | Use |
|---|---|
| `0x01` OUT | all commands [T] |
| `0x83` IN | immediate replies [T] |
| `0x84` IN | replies that wait for a finger [T] |
| `0x82` IN | raw image data [P]; unused here |

## Commands

Replies start with `40`. The second byte is a status or a value.

| Bytes sent | Total length | Reply | Meaning |
|---|---|---|---|
| `40 19` | 2 | 2 bytes, `02 83` for 2.83 [H] | firmware version [P] |
| `40 ff 04` | 3 | `40 NN` | number of stored templates [T] |
| `40 ff 12 SS` | 4 | 64 bytes, 70 on 0c00 [H]: `40`, status, label | label of slot SS, 0 to 9 [T]; not on 0c00, see below |
| `40 ff 03` | 3 | `40 SS` on `0x84` | match a finger; SS is the slot [T] |
| `40 ff 01 SS 08 NN 00` | 7 | `40 ST` on `0x84` | enroll touch NN (0 to 7) for slot SS [T] |
| `40 ff 10` | 3 | `40 ST SS` | is the new finger already stored? [T] |
| `40 ff 11 FF label` | 72 | `40 ST` | store it; FF is `f0 \| (slot + 5)` [T] |
| `40 ff 13 FF label` | 72 | `40 ST` | delete; same layout [T] |
| `40 ff 02` | 3 | `40 ST` [P]; none on 0c00 [H] | stop waiting for a finger |
| `40 ff 99` | 3 | none | erase everything; the chip is busy for about 5 s [T][P] |

The prototype also lists commands this driver never sends, including one that
switches the chip to its bootloader (`42 01 …`) and a watchdog reset
(`40 27 …`).

## Status byte

| Value | Meaning |
|---|---|
| `00` to `0f` | success, or the slot or count |
| `41` `42` `43` `44` | move the finger down, right, up, left |
| `fb` | sensor dirty or wet |
| `fe` | not enough of the finger on the sensor |
| `fd` | no match |
| `dd` | storage full |
| `ff` | refused in the current state |

## Behaviour to watch for

- **An 0c00 does not show its slots** [H]. Whatever slot is asked for, it gives
  the label of the finger that matched last. That label outlives a stop command
  and a USB reset; after a touch that does not match, the reader refuses
  (`40 ff`). Its templates cannot be listed.
- **An 0c00 picks the slot itself** [H]. With slot 0 free and slot 1 in use,
  enrolling "into slot 1" stored in slot 0 and left slot 1 alone. Nothing in
  the replies says so; only a later match gives the real slot.
- **An 0c00 deletes by label** [H]. Naming slot 1 with the label of the
  template in slot 0 deleted that template. A label it does not have is refused
  (`40 ff`).
- **A finger wait outlives the program that started it** [H]. After an enroll
  touch was requested and dropped, and the reader reset over USB, a touch still
  left `40 00` on `0x84`. The next identify would read that as "slot 0
  matched", and slot info would name the last person who unlocked. A stop
  command ends the wait, also after such a reset (3 of 3 tries). A new identify
  seems to replace it too (one try).
- **A touch while nothing waits is forgotten** [H]: an identify sent a second
  later got no reply (3 of 3 tries).
- **Replies do not say what they answer.** Clear both reply endpoints before
  trusting one.
- **A finger left on the sensor** counts for the next command too [H].
- **Slots have gaps.** After slot 0 is deleted, slot 1 stays slot 1 while the
  count drops to 1 [T]. The count is not the next free slot.
- **Unused slots** read as zeros if never used and `ff` once deleted [T].
  Labels can outlive an erase of the whole chip [P].
- **The count sometimes comes back as an empty packet** [P]. Asking again works.
- **04f3:0c5e** is similar, but needs a setup command, takes 9 touches to enroll
  and erases with another command, as measured in
  [libfprint merge request 724](https://gitlab.freedesktop.org/libfprint/libfprint/-/merge_requests/724).
  The driver does not support it.
