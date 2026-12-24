# ELAN "Match-on-Chip 2" (elanmoc2) USB protocol

> Later findings are in [`elanmoc2/PROTOCOL.md`](../elanmoc2/PROTOCOL.md). Most
> important for security: on `0c00` the last matched label, an unfinished enroll
> wait and an unread reply all survive a USB reset.

Sensor family: USB `04f3:0c00`, `0c4c`, `0c5e`, `0c7c`, `0c90`.
Reference part for this document: **`04f3:0c00`, `ELAN:ARM-M4`, `bcdDevice 2.83`**.

## Provenance and confidence

Two different classes of statement appear below. They are labelled, because
conflating them would be dishonest:

| Label | Meaning |
|---|---|
| **[OBSERVED]** | Read directly off the physical `04f3:0c00` on this machine. |
| **[PORTED]** | Transcribed from the `elanmoc2` driver source. **Not yet confirmed against `0c00` hardware.** |

Source for every **[PORTED]** claim:
`libfprint/drivers/elanmoc2/{elanmoc2.c,elanmoc2.h}` on branch `elanmoc2` @
`11f0316d` (`v1.94.9-11-g11f0316d`) of
<https://gitlab.freedesktop.org/Depau/libfprint.git>, licensed LGPL-2.1-or-later.

That driver was developed against **`0c4c`**, not `0c00`. `0c00` appears in its
ID table, but the branch head is titled "WIP add 0c7c". Treat byte-level details
as plausible-but-unverified for `0c00` until a capture says otherwise.

## USB topology [OBSERVED]

```
idVendor           0x04f3  (Elan Microelectronics)
idProduct          0x0c00
bcdDevice          2.83
bcdUSB             2.00        speed: full (12 Mbps)
bDeviceClass       0x00        bMaxPacketSize0: 8
iManufacturer      "ELAN"      iProduct: "ELAN:ARM-M4"      iSerial: none
bNumConfigurations 1           MaxPower: 100 mA, bus powered, remote wakeup
```

One interface, vendor-specific, **eight bulk endpoints**, all 64-byte:

```
IF 0 alt 0: bInterfaceClass 0xff, bInterfaceSubClass 0x00, bInterfaceProtocol 0x00
  EP 0x81 IN  Bulk 64   EP 0x01 OUT Bulk 64
  EP 0x82 IN  Bulk 64   EP 0x02 OUT Bulk 64
  EP 0x83 IN  Bulk 64   EP 0x03 OUT Bulk 64
  EP 0x84 IN  Bulk 64   EP 0x04 OUT Bulk 64
```

No kernel driver binds this interface (`usb-devices` reports `Driver=(none)`),
so userspace may claim it without detaching anything.

### Stray HID descriptor [OBSERVED]

The vendor-class interface carries a class-specific descriptor that `lsusb`
cannot decode and prints as `** UNRECOGNIZED: 09 21 10 01 00 01 22 15 00`:

| offset | field | value |
|---|---|---|
| 0 | bLength | 9 |
| 1 | bDescriptorType | `0x21` (HID) |
| 2–3 | bcdHID | 1.10 |
| 4 | bCountryCode | 0 |
| 5 | bNumDescriptors | 1 |
| 6 | subordinate bDescriptorType | `0x22` (Report) |
| 7–8 | subordinate wDescriptorLength | **21 bytes** |

The `elanmoc2` driver ignores this entirely and uses only bulk transfers.

### The 21-byte report descriptor  [OBSERVED]

Fetched with `sudo probe`, which issues the standard `GET_DESCRIPTOR(0x22)`
(bmRequestType `0x81`, IN | Standard | Interface) — read-only and spec-defined:

```
09 c7  a1 01  05 ff  85 bc  09 c4  15 00  25 ff  95 07  75 08  b1 02  c0
```

| bytes | item | meaning |
|---|---|---|
| `09 c7` | Local: Usage | `0xC7` |
| `a1 01` | Main: Collection | Application |
| `05 ff` | Global: Usage Page | `0xFF` (vendor-defined) |
| `85 bc` | Global: Report ID | `0xBC` |
| `09 c4` | Local: Usage | `0xC4` |
| `15 00` | Global: Logical Minimum | 0 |
| `25 ff` | Global: Logical Maximum | 255 |
| `95 07` | Global: Report Count | 7 |
| `75 08` | Global: Report Size | 8 bits |
| `b1 02` | Main: **Feature** | Data, Var, Abs |
| `c0` | Main: End Collection | |

One vendor-defined Application collection containing exactly one **Feature**
report: ID `0xBC`, seven 8-bit fields, so an 8-byte report counting the ID.

The significant part is what is *absent*: **no Input item and no Output item.**
A HID interface with only a Feature report has no data pipe — Feature reports
travel over the control endpoint via `GET_REPORT`/`SET_REPORT`. That is
consistent with the endpoint layout, which has no interrupt endpoint at all
(all eight endpoints are bulk). So this descriptor does not describe a second
data path competing with the bulk protocol; it describes a **control-endpoint
side channel** that `elanmoc2` never uses.

Two non-conformances worth recording:

- `bInterfaceClass` is `0xff` (vendor-specific), **not** `0x03` (HID), yet the
  interface carries a class-specific HID descriptor and answers
  `GET_DESCRIPTOR(0x22)`. A HID descriptor on a non-HID interface is out of
  spec; it reads as vestigial, most likely shared ELAN firmware scaffolding.
- The first item is a Local `Usage` **before** any `Usage Page`, and the
  `Usage Page` that follows is a 1-byte `0xFF` (page `0x00FF`) rather than a
  2-byte page in the `0xFF00`–`0xFFFF` vendor range. Both are sloppy but
  common in vendor firmware.

Nothing here has been exercised — no `GET_REPORT` has been sent. What the
`0xBC` feature report *contains* is untested, and probing it would mean issuing
a vendor-defined request, which is outside the read-only scope of `probe`.

## Endpoint roles [PORTED]

```c
#define ELANMOC2_EP_CMD_OUT      (0x1 | FPI_USB_ENDPOINT_OUT)   /* 0x01 */
#define ELANMOC2_EP_CMD_IN       (0x3 | FPI_USB_ENDPOINT_IN)    /* 0x83 */
#define ELANMOC2_EP_MOC_CMD_IN   (0x4 | FPI_USB_ENDPOINT_IN)    /* 0x84 */
```

All three exist on `0c00` [OBSERVED]. Endpoints `0x02`, `0x04`, `0x81`, `0x82`
are present in hardware but unused by this protocol; `0x82` is `ELAN_EP_IMG_IN`
in the sibling `elan`/`elanmoc` drivers, which suggests the silicon is shared
with image-capable parts.

## Framing [OBSERVED on 04f3:0c00]

Confirmed on hardware. `get_enrolled_count` sent as `40 ff 04` on EP `0x01`
returned `40 01` on EP `0x83` in 78 µs. `finger_info` sent as `40 ff 12 NN`
returned a reply also beginning `0x40`. The magic byte, the endpoint pair and
the opcode encoding are therefore real, not inferred.

**Exception: `get_fw_ver` does not use this framing.** See below.


Every request and every response begins with the byte `0x40`.

```
Request  (bulk OUT, EP 0x01):
    [0x40] [opcode, 1 or 2 bytes] [payload ...] [0x00 padding ...]
    total length == cmd.out_len exactly (short writes are an error)

Response (bulk IN, cmd.ep_in):
    exactly cmd.in_len bytes
    resp[0] MUST be 0x40, else FP_DEVICE_ERROR_PROTO
```

From `elanmoc2_prepare_cmd`:

```c
buffer->data[0] = 0x40;
memcpy (&buffer->data[1], cmd->cmd, cmd->is_single_byte_command ? 1 : 2);
```

The buffer is zero-filled first, so all padding is `0x00`. Command-specific
payload bytes are written into fixed positions after the opcode.

## Hardware-confirmed behaviour on 04f3:0c00

Captured with `sudo elanctl dump` (raw mode, frame-magic check disabled):

```
get_fw_ver          out= 2B in= 2B ep=0x83 -> [02 83]   (94 µs)
get_enrolled_count  out= 3B in= 2B ep=0x83 -> [40 01]   (78 µs)
finger_info(0..9)   out= 4B in= 2B ep=0x83 -> [40 ff]   (155-183 µs, all 10 slots)
```

### 1. `get_fw_ver` returns raw BCD with no frame magic  [OBSERVED]

Reply is `02 83`. The device descriptor reports `bcdDevice 2.83`. Decoding each
byte as packed BCD gives major 2, minor 83 — an exact match. So the reply is a
bare two-byte version, **not** a `0x40`-framed message.

The reference driver would reject this as `FP_DEVICE_ERROR_PROTO`. It never
notices because **`cmd_get_fw_ver` is defined in `elanmoc2.h` but never
referenced anywhere in `elanmoc2.c`** — the command is dead code upstream, so
its reply framing has never been exercised. Likely an upstream bug.

### 2. `finger_info` ignores its slot argument  [OBSERVED]

`ff 12` returns the record of the **most recently identified finger**, not the
record for the slot in payload byte 3. With no successful identify since the
device was opened, it answers with a 2-byte `40 ff`.

Demonstrated by two `elanctl dump` runs with a different last-identified finger
before each. Three fingers are enrolled (6, 7, 8); all ten slots answer
identically in both runs, including the seven that hold nothing:

| last identify before the dump | what all ten slots return |
|---|---|
| slot 2, finger 6 (right-thumb) | `FP1-20260906-6-3EC6E5EF-jvikramsrd` |
| slot 1, finger 8 (right-middle) | `FP1-20260906-8-00B0ACA7-jvikramsrd` |

The second run was predicted before it was made. Raw capture in
`logs/20260906T132221Z_ff12-ignores-slot-index.txt`.

**This is why an earlier revision of these notes recorded "`finger_info` is
rejected on every slot".** `elanctl` probes slots cold, with no identify in
front. At that time no identify had succeeded since the device was opened, so
there was no current record and every slot returned the same `40 ff`. The
identical replies were the real signal; the value was incidental. Probing a
match-on-chip command outside the driver's state machine measures sensor state,
not command support — the mistake is easy to repeat and worth naming.

The reference driver is unaffected. Both `cmd_finger_info` call sites — the
identify path and the enroll re-enroll check — issue it immediately after an
`ff 03` that names the slot, so they always receive the record they meant to
ask for. There is no list/enumerate vfunc. Any future code that walks slots
without identifying first would silently read one record repeatedly.

### 3. `enroll` and `commit` work  [OBSERVED]

Through the `elanmoc2` C driver on real hardware: 8 enroll stages at roughly
0.7 s each, then `commit` (`ff 11`) succeeded and the template was stored. So
`ff 01` and `ff 11` are correct as documented for this PID.

The enroll state machine gates on `identify` (`ff 03`), **not** on
`check_enroll_collision` (`ff 10`). `ff 10` is sent later, after the last touch
and before the commit (`ENROLL_LATE_REENROLL_CHECK`); an earlier version of this
page said that it is never sent.
When `identify` reports no match, the driver jumps straight to `ENROLL_ENROLL`
and the broken `finger_info` is never reached.

Re-enrolling a finger the sensor already holds was previously recorded here as
the failing case — `identify` returns a slot index, `finger_info` is issued and
rejected, the delete is built from a malformed reply, and the driver escalates
to `ENROLL_WIPE_SENSOR`. **That chain does not hold.** The `finger_info` in that
path follows an identify that just named the slot, so it returns a well-formed
record (§2) and the delete is built correctly. The escalation code exists, but
nothing observed on `0c00` reaches it.

### 4. `resp[1]` is a real count, and `ff 12` is the broken part  [OBSERVED]

This was recorded as an unresolved contradiction — `get_enrolled_count`
reporting `1` while no slot returned readable content — with two candidate
explanations: either `resp[1] = 0x01` is a *status* byte rather than a count,
or the count is genuine and templates simply are not addressable through
`ff 12` on this device.

**The second is correct.** The byte was observed taking two different values
according to what the sensor actually held:

| device state | `get_enrolled_count` | source |
|---|---|---|
| one template stored | `40 01` | `elanctl dump`, above |
| after `delete` + wipe, nothing stored | `0` | driver log, below |

From `logs/20260906T111322Z_reenroll-fprintd-deletes-first.txt`, after
`DELETE_NUM_STATES` reported "Finger 0 deleted" and the wipe was sent:

```
[elanmoc2] IDENTIFY_NUM_STATES entering state 0
Querying number of enrolled fingers
Sent query for number of enrolled fingers
[elanmoc2] IDENTIFY_NUM_STATES entering state 1
No fingers enrolled, no need to identify finger
...
[elanmoc2] ENROLL_NUM_STATES entering state 1
Enrolled count is 0, proceeding with enroll stage
```

Those are the reference driver's own reads of `data_in[1]` from `ff 04`. A
fixed status byte cannot read `0x01` in one state and `0x00` in another, so
`resp[1]` tracks device template state and the `[PORTED]` semantics below hold
on `0c00`.

**Resolved:** with three fingers enrolled the same query returns `40 03`, so it
is a true count and not a "holds at least one" flag.

The consequence for §2 is that the count was never the suspect part: the sensor
genuinely holds the template it says it holds, and `ff 12` is where `0c00`
diverges.

## Command table [PORTED]

| command | opcode | out_len | in_len | ep_in | cancellable | effect |
|---|---|---|---|---|---|---|
| `get_fw_ver` | `19` (1-byte) | 2 | 2 | `0x83` | no | read-only — **reply is unframed BCD, see above** |
| `get_enrolled_count` | `ff 04` | 3 | 2 | `0x83` | no | read-only |
| `finger_info` | `ff 12` | 4 | 64 | `0x83` | no | read-only — **rejected `40 ff` on 0c00** |
| `check_enroll_collision` | `ff 10` | 3 | 3 | `0x83` | no | read-only |
| `abort` | `ff 02` | 3 | 2 | `0x83` | no | transient |
| `identify` | `ff 03` | 3 | 2 | **`0x84`** | yes | transient |
| `enroll` | `ff 01` | 7 | 2 | **`0x84`** | yes | **persistent** |
| `commit` | `ff 11` | 72 | 2 | `0x83` | no | **persistent** |
| `delete` | `ff 13` | 72 | 2 | `0x83` | no | **persistent** |
| `wipe_sensor` | `ff 99` | 3 | 0 | `0x83` | no | **persistent** |

`get_fw_ver` is the only command using a single-byte opcode, so its frame is
exactly `40 19`. Every other command emits `40 ff XX`.

`wipe_sensor` expects **no reply** (`in_len == 0`) and stalls the sensor for
roughly five seconds; upstream logs "sensor will hang for ~5 seconds".

### Wire examples

```
get_enrolled_count   OUT 40 ff 04              IN  40 01        [OBSERVED]
get_fw_ver           OUT 40 19                 IN  02 83        [OBSERVED, unframed BCD]
finger_info(0)       OUT 40 ff 12 00           IN  40 ff        [OBSERVED, rejected]
finger_info (per elanmoc2, NOT seen on 0c00)  IN  40 xx <user-id ...>  (64 B)
identify             OUT 40 ff 03              IN  40 <status>            (on EP 0x84)
```

## Response semantics [PORTED]

### Enrolled count
`resp[1]` holds the number of enrolled fingers (`self->enrolled_num = data_in[1]`).

This query is issued with `short_is_error = false`: **a zero-length reply is
legal** and means "ask again". Upstream retries up to `ELANMOC2_MAX_RETRIES`
(3) before giving up with "Device refused to respond to query for number of
enrolled fingers".

### finger_info
Request: the slot index goes at **byte 3** — `buffer_out->data[3] = print_index`,
which is why `out_len` is 4.

Reply: 64 bytes. The user-id string starts at offset **2**, except on `0c5e`
where it starts at **3**. It is not NUL-terminated on the wire; copy out
`min(max_len, len - offset)` bytes and terminate yourself.

Maximum user-id length is `in_len - offset`, i.e. 62 bytes (61 on `0c5e`).

### Status byte
Status lives in `resp[1]`. Upstream's rule, verbatim from the source comment:

> Regular status codes never have the most-significant nibble set; errors do

```c
if ((data_in[1] & 0xF0) == 0)   /* ordinary status, operation may be retried */
```

For a successful `identify`, the low nibble carries the matched slot index.

| byte | meaning | retryable |
|---|---|---|
| `0x00`–`0x0f` | ordinary status / slot index | yes |
| `0x41` | move finger down | yes |
| `0x42` | move finger right | yes |
| `0x43` | move finger up | yes |
| `0x44` | move finger left | yes |
| `0xdd` | template storage full | no |
| `0xfb` | sensor surface dirty | yes |
| `0xfd` | no matching enrolled finger | no |
| `0xfe` | not enough finger surface | yes |
| `0xff` | command rejected **[OBSERVED, not in reference driver]** | no |

## Device parameters [PORTED]

```
ELANMOC2_ENROLL_TIMES     8      enroll stages before a template completes
ELANMOC2_MAX_PRINTS      10      template slots on the sensor
ELANMOC2_MAX_RETRIES      3      retries for a zero-length reply
ELANMOC2_CMD_MAX_LEN      2      maximum opcode length
send/recv timeout     10000 ms
scan type             FP_SCAN_TYPE_PRESS
```

Driver-data variants: `ELANMOC2_ALL_DEV = 0` for every PID except `0c5e`, which
sets `ELANMOC2_DEV_0C5E (1 << 0)` and shifts the user-id offset by one.

## Security properties

This is a **match-on-chip** sensor (`FP_TYPE_DEVICE`, not `FP_TYPE_IMAGE_DEVICE`).
Matching happens inside the sensor and the biometric template is never
transferred over USB. `finger_info` returns only an application-assigned user-id
string — there is no command in the table that reads out a template.

Refusing to export templates is therefore not a policy this driver enforces on
top of the hardware; the hardware does not offer the capability.

## Open questions

1. **Is `ff 12` ignoring its slot index specific to `0c00`?** Needs a second
   PID to compare against: identify with one finger, then read a slot
   belonging to a different one.
2. `commit` and `delete` are both `out_len == 72`. The 69-byte payload layout
   after `40 ff XX` is not documented here and was not traced.
3. Do endpoints `0x02`/`0x04`/`0x81`/`0x82` respond to anything on `0c00`?
   (They volunteer nothing unprompted — see below — but have not been probed
   with an OUT first.)
4. Does `0c00` need a quirk flag of its own, in the manner of
   `ELANMOC2_DEV_0C5E`? The `ff 12` rejection suggests yes.
5. What does the `0xBC` HID feature report contain? Reading it needs a
   `GET_REPORT`, which is outside `probe`'s read-only standard-request scope.
6. What does `resp[2]` of `check_enroll_collision` mean? It is `0xff` here and
   the driver never reads it.

### Resolved

- ~~What are the 21 bytes of the HID report descriptor, and why does a
  bulk-only vendor device advertise one?~~ Fetched and decoded above: a single
  vendor Feature report (ID `0xBC`, 7×8 bits) with no Input or Output items —
  a control-endpoint side channel, not a data path.
- ~~Is `get_enrolled_count`'s `0x01` a count or a status?~~ A count: `0` with
  nothing enrolled, `1` with one template, `3` with three (§4).
- ~~Why is `ff 12` rejected on `0c00`?~~ It isn't. It ignores its slot argument
  and returns the last-identified record, answering `40 ff` only when no
  identify has succeeded since the device was opened (§2).
- ~~Does the device volunteer any data on a bulk IN with no prior OUT?~~ No.
  All four bulk IN endpoints (`0x81`, `0x82`, `0x83`, `0x84`) time out after
  300 ms with nothing sent. The protocol is strictly request/response.
