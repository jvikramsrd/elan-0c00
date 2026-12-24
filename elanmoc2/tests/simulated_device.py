#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-2.1-or-later
"""Drives the built libfprint against a simulated reader.

The simulation answers the usbfs ioctls that libusb makes, so everything from
the public libfprint API down to the USB transfers is the real code. How the
simulated chip behaves is taken from the recording in crates/core/tests; this
checks the driver, not the hardware.

Usage: tests/run-simulated.sh BUILD_DIR
"""

import errno
import os
import struct
import sys
import threading
import time
import unittest

import gi

gi.require_version("FPrint", "2.0")
gi.require_version("UMockdev", "1.0")
from gi.repository import FPrint, Gio, GLib, UMockdev  # noqa: E402

IS_0C00 = os.environ.get("ELAN_PID", "0c00") == "0c00"
NODE = "/dev/bus/usb/001/002"
SUBMIT, REAP_NDELAY, DISCARD = 0x8038550A, 0x4008550D, 0x550B
CLAIM, RELEASE, RESET, CAPS = 0x8004550F, 0x80045510, 0x5514, 0x8004551A
URB_SIZE = 56


class Chip:
    """The reader's firmware.

    As seen on real readers: an 0c00 answers slot info with the finger that
    matched last, whatever the slot, in 70 bytes; it stores in the first free
    slot and deletes by label. It never answers an abort, and neither a wait nor
    a reply nor the last label goes away with a USB reset. An 0c4c goes by the
    slot, and answers in 64.
    """

    def __init__(self):
        self.reset()

    def reset(self):
        self.slots = [None] * 10
        self.replies = {0x83: [], 0x84: []}
        self.touches = []
        self.waiting = None
        self.log = []
        self.hide_info = False
        self.empty_counts = 0
        self.late_touch = None
        self.delete_status = 0
        self.last_match = None
        self.abort_fails = False
        self.racing_touch = False
        self.stalls = 0

    def command(self, out):
        self.log.append(out)
        assert out[0] == 0x40, out.hex()
        op = out[2]
        quick = self.replies[0x83].append
        if op in (0x01, 0x03):
            if self.waiting and self.racing_touch:  # still busy with a touch
                self.replies[0x84].append(b"\x40\x00")
            self.waiting = op
            self.touch_if_ready()
        elif op == 0x02:
            if self.waiting and self.late_touch is not None:
                self.replies[0x84].append(bytes([0x40, self.late_touch]))
                self.late_touch = None
            self.waiting = None
            if not IS_0C00:
                quick(b"\x40\x00")
        elif op == 0x04:
            if self.empty_counts:
                self.empty_counts -= 1
                quick(b"")
            else:
                quick(bytes([0x40, sum(s is not None for s in self.slots)]))
        elif op == 0x10:
            quick(b"\x40\x00\xff")
        elif op == 0x11:
            slot = self.slots.index(None) if IS_0C00 else (out[3] & 0xF) - 5
            assert self.slots[slot] is None, f"overwrote slot {slot}"
            self.slots[slot] = out[4:]
            quick(b"\x40\x00")
        elif op == 0x12:
            label = self.last_match if IS_0C00 else self.slots[out[3]]
            if self.hide_info or (IS_0C00 and label is None):
                quick(b"\x40\xff")
            else:
                size = 70 if IS_0C00 else 64
                quick((b"\x40\x00" + (label or b"")).ljust(size, b"\0")[:size])
        elif op == 0x13:
            if IS_0C00 and self.delete_status == 0:
                self.slots = [None if s == out[4:] else s for s in self.slots]
            elif self.delete_status == 0:
                self.slots[(out[3] & 0xF) - 5] = None
            quick(bytes([0x40, self.delete_status]))
        elif op == 0x99:
            self.slots = [None] * 10
        else:
            raise AssertionError(out.hex())

    def touch_if_ready(self):
        if self.waiting and self.touches:
            status = self.touches.pop(0)
            if self.waiting == 0x03:
                self.last_match = self.slots[status] if status < 10 else None
            self.replies[0x84].append(bytes([0x40, status]))
            self.waiting = None

    def sent(self, op):
        return sum(len(o) > 2 and o[2] == op for o in self.log)


class Usb:
    """The usbfs side: turns ioctls into chip commands and replies."""

    def __init__(self, testbed, chip):
        self.chip, self.pending, self.done = chip, [], []
        self.failure = None
        ready = threading.Event()

        # Resetting blocks the caller's thread, so answer from another one.
        def serve():
            context = GLib.MainContext.new()
            context.push_thread_default()
            self.handler = UMockdev.IoctlBase()
            self.handler.connect("handle-ioctl", self.on_ioctl)
            testbed.attach_ioctl(NODE, self.handler)
            ready.set()
            GLib.MainLoop.new(context, False).run()

        threading.Thread(target=serve, daemon=True).start()
        ready.wait()

    def on_ioctl(self, _handler, client):
        try:
            result, code = self.ioctl(client)
        except Exception as error:  # surfaced by the test's tearDown
            self.failure = error
            result, code = -1, errno.EIO
        client.complete(result, code)
        return True

    def ioctl(self, client):
        request = client.get_property("request") & 0xFFFFFFFF
        arg = client.get_property("arg")
        if request == CAPS:
            arg.resolve(0, 4).update(0, struct.pack("I", 0))
        elif request == SUBMIT:
            key = bytes(arg.retrieve())
            urb = arg.resolve(0, URB_SIZE)
            fields = bytes(urb.retrieve())
            length = struct.unpack_from("i", fields, 24)[0]
            data = urb.resolve(16, length) if length else None
            entry = [key, urb, data, fields[1], length]
            if fields[1] & 0x80:
                self.pending.append(entry)
            else:
                command = bytes(data.retrieve())
                if self.chip.abort_fails and self.chip.waiting and command[2:3] == b"\x02":
                    self.finish(entry, -errno.EPIPE, 0)
                else:
                    self.chip.command(command)
                    self.finish(entry, 0, length)
        elif request == DISCARD:
            key = bytes(arg.retrieve())
            for entry in [e for e in self.pending if e[0] == key]:
                self.pending.remove(entry)
                self.finish(entry, -errno.ENOENT, 0)
                return 0, 0
            return -1, errno.EINVAL
        elif request == REAP_NDELAY:
            self.answer_reads()
            if not self.done:
                time.sleep(0.0005)  # the mocked node always polls as ready
                return -1, errno.EAGAIN
            arg.resolve(0, 8).set_ptr(0, self.done.pop(0))
        elif request not in (CLAIM, RELEASE, RESET):
            return -1, errno.ENOTTY
        return 0, 0

    def answer_reads(self):
        if self.chip.stalls and any(entry[3] == 0x84 for entry in self.pending):
            self.chip.stalls -= 1
            time.sleep(0.12)  # a busy computer: the time runs out first
            return
        self.chip.touch_if_ready()
        for entry in list(self.pending):
            replies = self.chip.replies[entry[3]]
            if replies:
                reply = replies.pop(0)
                assert len(reply) <= entry[4], "read too short for the reply"
                if reply:
                    entry[2].update(0, reply)
                self.pending.remove(entry)
                self.finish(entry, 0, len(reply))

    def finish(self, entry, status, length):
        entry[1].update(4, struct.pack("i", status))
        entry[1].update(28, struct.pack("i", length))
        self.done.append(entry[1])


class DriverTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.testbed = UMockdev.Testbed.new()
        here = os.path.dirname(os.path.abspath(__file__))
        with open(os.path.join(here, "device-0c00.umockdev")) as device:
            description = device.read()
        if not IS_0C00:
            description = description.replace("F304000C", "F3044C0C").replace("0c00", "0c4c")
        cls.testbed.add_from_string(description)
        cls.chip = Chip()
        cls.usb = Usb(cls.testbed, cls.chip)
        cls.context = FPrint.Context()
        cls.device = cls.context.get_devices()[0]

    def setUp(self):
        self.chip.reset()
        self.device.open_sync()

    def tearDown(self):
        self.device.close_sync()
        self.assertIsNone(self.usb.failure)
        self.assertEqual(self.chip.replies[0x83], [], "unread replies")
        self.assertEqual(self.device.get_finger_status(), FPrint.FingerStatusFlags.NONE)

    def enroll(self, finger, touches=(0,) * 8, username="vik"):
        template = FPrint.Print.new(self.device)
        template.set_finger(finger)
        template.set_username(username)
        self.chip.touches = list(touches)
        self.progress = []

        def on_progress(_device, stage, _print, _data, error):
            self.progress.append((stage, error and (error.domain, error.code)))

        return self.device.enroll_sync(template, None, on_progress, None)

    def identify(self, touch, gallery):
        self.chip.touches = [touch]
        return self.device.identify_sync(gallery)

    def assertFails(self, domain, code, call, *args):
        with self.assertRaises(GLib.Error) as caught:
            call(*args)
        self.assertTrue(caught.exception.matches(domain, code), caught.exception)

    def cancel_after(self, call, *args):
        # Long enough for the driver to have started waiting for a finger.
        cancellable = Gio.Cancellable()
        waits = self.chip.sent(0x01) + self.chip.sent(0x03)
        GLib.timeout_add(300, lambda: cancellable.cancel() or False)
        self.assertFails(Gio.io_error_quark(), Gio.IOErrorEnum.CANCELLED,
                         lambda: call(*args, cancellable))
        self.assertGreater(self.chip.sent(0x01) + self.chip.sent(0x03), waits)

    def test_features(self):
        self.assertEqual(self.device.get_driver(), "elanmoc2")
        self.assertEqual(self.device.get_nr_enroll_stages(), 8)
        for name in ("IDENTIFY", "VERIFY", "DUPLICATES_CHECK", "STORAGE",
                     "STORAGE_DELETE", "STORAGE_CLEAR"):
            self.assertTrue(self.device.has_feature(getattr(FPrint.DeviceFeature, name)), name)
        self.assertFalse(self.device.has_feature(FPrint.DeviceFeature.CAPTURE))
        self.assertEqual(self.device.has_feature(FPrint.DeviceFeature.STORAGE_LIST), not IS_0C00)

    def test_whole_life_of_a_print(self):
        retry = FPrint.device_retry_quark()
        first = self.enroll(FPrint.Finger.LEFT_INDEX, [0, 0xFE, 0x41, 0, 0, 0, 0, 0, 0, 0])
        self.assertEqual([s for s, e in self.progress if not e], [1, 2, 3, 4, 5, 6, 7, 8])
        errors = [e for _, e in self.progress if e]
        self.assertEqual(errors, [
            (GLib.quark_to_string(retry), int(FPrint.DeviceRetry.TOO_SHORT)),
            (GLib.quark_to_string(retry), int(FPrint.DeviceRetry.CENTER_FINGER)),
        ])
        second = self.enroll(FPrint.Finger.RIGHT_THUMB)

        if not IS_0C00:
            listed = self.device.list_prints_sync()
            self.assertEqual(len(listed), 2)
            self.assertTrue(listed[0].equal(first) and listed[1].equal(second))
            self.assertEqual(listed[0].get_username(), "vik")
            self.assertEqual(listed[1].get_finger(), FPrint.Finger.RIGHT_THUMB)

        # What fprintd saves on disk still matches after loading it.
        first = FPrint.Print.deserialize(first.serialize())

        self.chip.touches = [0]
        self.assertTrue(self.device.verify_sync(first)[0])
        self.chip.touches = [1]
        self.assertFalse(self.device.verify_sync(first)[0])
        self.chip.touches = [0xFD]
        self.assertFalse(self.device.verify_sync(first)[0])
        match, found = self.identify(1, [first, second])
        self.assertTrue(match.equal(second) and found.equal(second))
        match, found = self.identify(1, [first])
        self.assertIsNone(match)
        self.assertTrue(found.equal(second))
        self.assertEqual(self.identify(0xFD, [first]), (None, None))

        # Deleting leaves a gap that the next enroll fills.
        self.device.delete_print_sync(first)
        self.assertIsNone(self.chip.slots[0])
        self.assertIsNotNone(self.chip.slots[1])
        self.assertEqual(self.chip.sent(0x99), 0)
        third = self.enroll(FPrint.Finger.LEFT_THUMB)
        self.assertIsNotNone(self.chip.slots[0])
        self.assertIsNotNone(self.chip.slots[1])
        self.assertTrue(self.identify(0, [second, third])[0].equal(third))
        self.assertTrue(self.identify(1, [second, third])[0].equal(second))
        # The deleted print does not match the finger that took its slot.
        self.chip.touches = [0]
        self.assertFalse(self.device.verify_sync(first)[0])

        # Deleting one print leaves the other, wherever they are stored.
        self.device.delete_print_sync(second)
        self.assertEqual([s is not None for s in self.chip.slots[:2]], [True, False])
        self.assertTrue(self.identify(0, [third])[0].equal(third))

        self.device.clear_storage_sync()
        self.assertEqual(self.chip.slots, [None] * 10)
        # Deleting something that is already gone is not an error.
        self.device.delete_print_sync(third)

    def test_long_user_name_still_matches(self):
        saved = self.enroll(FPrint.Finger.LEFT_INDEX, username="n" * 120)
        self.chip.touches = [0]
        self.assertTrue(self.device.verify_sync(saved)[0])
        if not IS_0C00:
            self.assertTrue(self.device.list_prints_sync()[0].equal(saved))
        self.device.delete_print_sync(saved)
        self.assertIsNone(self.chip.slots[0])

    def test_print_from_another_system(self):
        self.chip.slots[3] = bytes(range(1, 69))
        match, found = self.identify(3, [])
        self.assertIsNone(match)
        self.assertTrue(found.get_device_stored())
        self.device.delete_print_sync(found)
        self.assertIsNone(self.chip.slots[3])

    def test_retry(self):
        saved = self.enroll(FPrint.Finger.LEFT_INDEX)
        self.chip.touches = [0xFB]
        self.assertFails(FPrint.device_retry_quark(), FPrint.DeviceRetry.REMOVE_FINGER,
                         self.device.verify_sync, saved)
        self.assertFails(FPrint.device_retry_quark(), FPrint.DeviceRetry.CENTER_FINGER,
                         self.identify, 0x44, [saved])

    def test_errors(self):
        quark, codes = FPrint.device_error_quark(), FPrint.DeviceError
        saved = self.enroll(FPrint.Finger.LEFT_INDEX)
        self.chip.empty_counts = 2
        self.assertTrue(self.identify(0, [saved])[0].equal(saved))
        self.chip.empty_counts = 4
        self.assertFails(quark, codes.PROTO, self.device.identify_sync, [saved])
        self.chip.hide_info = True
        self.assertFails(quark, codes.GENERAL, self.identify, 0, [saved])
        if IS_0C00:
            self.assertFails(quark, codes.NOT_SUPPORTED, self.device.list_prints_sync)
        else:
            self.assertFails(quark, codes.GENERAL, self.device.list_prints_sync)
        self.chip.hide_info = False
        self.chip.delete_status = 0x77
        self.assertFails(quark, codes.GENERAL, self.device.delete_print_sync, saved)
        self.assertIsNotNone(self.chip.slots[0])
        self.chip.slots = [b"FP1-x"] * 10
        self.assertFails(quark, codes.DATA_FULL, self.enroll, FPrint.Finger.LEFT_THUMB)
        self.assertEqual(self.chip.sent(0x99), 0)

    def test_cancel(self):
        saved = self.enroll(FPrint.Finger.LEFT_INDEX)
        for _ in range(3):
            self.cancel_after(self.device.verify_sync, saved)
            self.cancel_after(self.device.identify_sync, [saved])
        self.cancel_after(self.device.enroll_sync, FPrint.Print.new(self.device))
        # One before each of the 8 finger sessions, and one per cancel.
        self.assertEqual(self.chip.sent(0x02), 8 + 7)
        self.assertEqual(sum(s is not None for s in self.chip.slots), 1)
        self.chip.touches = [0]
        self.assertTrue(self.device.verify_sync(saved)[0])

    def test_touch_during_cancel_does_not_unlock_later(self):
        saved = self.enroll(FPrint.Finger.LEFT_INDEX)
        self.chip.late_touch = 0  # a match that arrives while stopping
        self.cancel_after(self.device.verify_sync, saved)
        self.chip.touches = [0xFD]  # now a stranger's finger
        self.assertFalse(self.device.verify_sync(saved)[0])

    # Attacks. In each one the owner has unlocked before, so an 0c00 still names
    # the owner, and a reply that means "slot 0" is left over from an earlier
    # wait. Nobody, or a stranger, touches the sensor.

    def owner_unlocks(self):
        saved = self.enroll(FPrint.Finger.LEFT_INDEX)
        self.chip.touches = [0]
        self.assertTrue(self.device.verify_sync(saved)[0])
        return saved

    def assertStrangerRejected(self, saved):
        # A leftover reply is there at once, so first nobody touches the sensor.
        self.chip.touches = []
        self.cancel_after(self.device.verify_sync, saved)
        self.chip.touches = [0xFD]
        self.assertFalse(self.device.verify_sync(saved)[0], "a stranger was let in")
        self.chip.touches = [0xFD]
        self.assertIsNone(self.device.identify_sync([saved])[0], "a stranger was let in")
        self.chip.touches = [0]
        self.assertTrue(self.device.verify_sync(saved)[0])

    def test_attack_reply_left_by_a_crash(self):
        saved = self.owner_unlocks()
        self.device.close_sync()
        self.chip.replies[0x84].append(b"\x40\x00")
        self.device.open_sync()
        self.assertStrangerRejected(saved)

    def test_attack_wait_left_by_a_crash(self):
        saved = self.owner_unlocks()
        self.device.close_sync()
        self.chip.waiting = 0x01
        self.chip.racing_touch = True
        self.device.open_sync()
        self.assertStrangerRejected(saved)

    def test_attack_touch_after_cancelled_enroll(self):
        saved = self.owner_unlocks()
        self.cancel_after(self.device.enroll_sync, FPrint.Print.new(self.device))
        self.chip.replies[0x84].append(b"\x40\x00")
        self.assertStrangerRejected(saved)

    def test_attack_reader_cannot_be_stopped(self):
        saved = self.owner_unlocks()
        self.chip.abort_fails = True
        self.cancel_after(self.device.verify_sync, saved)
        self.chip.abort_fails = False
        self.chip.racing_touch = True
        self.chip.replies[0x84].append(b"\x40\x00")
        self.assertStrangerRejected(saved)

    def test_attack_flood_of_replies(self):
        saved = self.owner_unlocks()
        self.chip.replies[0x84] = [b"\x40\x00"] * 200
        self.assertFails(FPrint.device_error_quark(), FPrint.DeviceError.PROTO,
                         self.device.verify_sync, saved)
        self.chip.replies[0x84].clear()

    def test_attack_on_a_busy_computer(self):
        saved = self.owner_unlocks()
        self.chip.replies[0x84].append(b"\x40\x00")
        self.chip.stalls = 1
        self.assertStrangerRejected(saved)
        self.assertEqual(self.chip.stalls, 0)


if __name__ == "__main__":
    unittest.main(verbosity=2)
