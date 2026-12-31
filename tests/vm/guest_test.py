#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-2.1-or-later
"""Tests of the elanfp kernel driver. Runs as root in the test VM, see run.sh.

driver  libfprint on top of the kernel driver, attacks included
kernel  /dev/elanfp itself: bad input, killed programs, unplugging
system  fprintd, PAM, sudo, SELinux and the systemd sandbox, as installed
"""

import ctypes
import errno
import fcntl
import os
import random
import signal
import stat
import struct
import subprocess
import sys
import threading
import time
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
os.environ["ELAN_PID"] = os.environ.get("ELAN_PID", "0c00")

import sensor  # noqa: E402

PID = int(os.environ["ELAN_PID"], 16)
NODE = "/dev/elanfp"
INFO, START, NEXT, CANCEL = 0x8010E700, 0x408CE701, 0x808CE702, 0xE703
IDENTIFY, ENROLL, LIST, DELETE, CLEAR = range(5)
SLOW = int(os.environ.get("VM_SLOW", "1"))  # for programs, not for the driver
TOUCH, BAD_TOUCH, STAGE, MATCH, NO_MATCH, PRINT, ENROLLED, DONE, FAILED = range(9)


def wait_for(condition, seconds=5, what="condition"):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        value = condition()
        if value:
            return value
        time.sleep(0.01)
    raise AssertionError(f"timed out: {what}")


OTHER = b"somebody else".ljust(68, b"\0")


def plug(pid=PID, slots=()):
    device = sensor.Sensor(pid)
    for slot in slots:
        device.chip.slots[slot] = OTHER
    wait_for(lambda: not os.path.exists(NODE), what="the last reader to go")
    device.attach()
    wait_for(lambda: os.path.exists(NODE), what="/dev/elanfp")
    subprocess.run(["udevadm", "settle"], check=True)
    return device


def unplug(device):
    device.detach()
    wait_for(lambda: not os.path.exists(NODE), what="no /dev/elanfp")


def start(fd, operation, slot=0, name=b"", id_len=None):
    size = len(name) if id_len is None else id_len
    fcntl.ioctl(fd, START, struct.pack("III", operation, slot, size) + name.ljust(128, b"\0"))


def next_event(fd):
    data = fcntl.ioctl(fd, NEXT, bytes(140))
    kind, value, size = struct.unpack_from("III", data)
    return kind, value, data[12:12 + size]


def finish(fd):
    events = []
    while not events or events[-1][0] not in (DONE, FAILED):
        events.append(next_event(fd))
    return events


def kernel_log():
    return subprocess.run(["dmesg"], capture_output=True, text=True).stdout


class KernelTest(unittest.TestCase):
    def setUp(self):
        # An empty reader says "no match" at once and does not wait for a finger.
        self.sensor = plug(slots=[5])
        self.chip = self.sensor.chip
        self.fds = []

    def tearDown(self):
        for fd in self.fds:
            os.close(fd)
        unplug(self.sensor)
        self.assertIsNone(self.sensor.failure)

    def open(self):
        fd = os.open(NODE, os.O_RDWR | os.O_CLOEXEC)
        self.fds.append(fd)
        return fd

    def close(self, fd):
        self.fds.remove(fd)
        os.close(fd)

    def assertErrno(self, code, call, *args):
        with self.assertRaises(OSError) as caught:
            call(*args)
        self.assertEqual(caught.exception.errno, code, caught.exception)

    def enroll(self, fd, name=b"owner"):
        self.chip.touches = [0] * 8
        start(fd, ENROLL, name=name)
        events = finish(fd)
        self.assertEqual(events[-1][0], DONE)
        self.assertEqual([e[2] for e in events if e[0] == ENROLLED], [name])

    def test_node_is_private(self):
        node = os.stat(NODE)
        self.assertEqual(stat.S_IMODE(node.st_mode), 0o600)
        self.assertEqual((node.st_uid, node.st_gid), (0, 0))
        fd = self.open()
        self.assertErrno(errno.EBUSY, os.open, NODE, os.O_RDWR)
        info = struct.unpack("IHHII", fcntl.ioctl(fd, INFO, bytes(16)))
        self.assertEqual(info, (1, 0x04F3, PID, 8, 0 if PID == 0x0C00 else 1))
        self.close(fd)
        self.open()

    def test_round_trip(self):
        fd = self.open()
        self.enroll(fd)
        self.chip.touches = [0]
        start(fd, IDENTIFY)
        kinds = [e[0] for e in finish(fd)]
        self.assertEqual(kinds, [TOUCH, MATCH, DONE])
        self.chip.touches = [0xFD]
        start(fd, IDENTIFY)
        self.assertEqual([e[0] for e in finish(fd)], [TOUCH, NO_MATCH, DONE])
        start(fd, DELETE, 0, b"owner")
        self.assertEqual(finish(fd)[-1][0], DONE)
        self.assertEqual(self.chip.slots, [None] * 5 + [OTHER] + [None] * 4)

    def test_touch_as_the_time_runs_out(self):
        fd = self.open()
        for _ in range(3):
            self.sensor.reply_on_timeout = b"\x40\xfd"
            start(fd, IDENTIFY)
            self.assertEqual([e[0] for e in finish(fd)], [TOUCH, NO_MATCH, DONE])
            self.assertIsNone(self.sensor.reply_on_timeout)

    def test_bad_input(self):
        fd = self.open()
        self.assertErrno(errno.EINVAL, next_event, fd)
        self.assertErrno(errno.ENOTTY, fcntl.ioctl, fd, 0xE7FF, 0)
        # The same number with another size is another command.
        self.assertErrno(errno.ENOTTY, fcntl.ioctl, fd, 0x4000E701, 0)
        for request in (INFO, START, NEXT):
            if request == NEXT:
                self.chip.touches = [0xFD]
                start(fd, IDENTIFY)
            for address in (0, 1, 0xFFFF800000000000, 0xFFFFFFFFFFFFFFFF):
                libc = ctypes.CDLL(None, use_errno=True)
                result = libc.ioctl(fd, ctypes.c_ulong(request), ctypes.c_ulong(address))
                self.assertEqual((result, ctypes.get_errno() in (errno.EFAULT, errno.EINVAL)),
                                 (-1, True), (hex(request), hex(address)))
        self.close(fd)
        fd = self.open()
        for operation in (5, 77, 0xFFFFFFFF):
            self.assertErrno(errno.EINVAL, start, fd, operation)
        for size in (129, 0x80000000, 0xFFFFFFFF):
            self.assertErrno(errno.EINVAL, start, fd, ENROLL, 0, b"x", size)
        self.assertErrno(errno.EINVAL, start, fd, ENROLL)
        self.assertErrno(errno.EINVAL, start, fd, DELETE)
        self.assertErrno(errno.EINVAL, start, fd, DELETE, 256, b"x")
        start(fd, IDENTIFY)
        self.assertErrno(errno.EBUSY, start, fd, IDENTIFY)
        self.assertEqual(self.chip.sent(0x99), 0)

    def test_random_calls(self):
        rng = random.Random(1)
        requests = [INFO, START, NEXT, CANCEL, 0xE700, 0xC08CE702]
        end = time.monotonic() + 8
        calls = matches = 0
        while time.monotonic() < end:
            fd = self.open()
            for _ in range(rng.randrange(1, 30)):
                request = rng.choice(requests)
                data = struct.pack("III", rng.choice([0, 1, 2, 3, 4, 9]), rng.choice([0, 9, 10, 255, 999]),
                                   rng.choice([0, 5, 128, 129])) + rng.randbytes(128)
                with self.sensor.lock:
                    self.chip.touches = [0xFD]  # never the owner
                    if rng.random() < 0.3:
                        self.chip.replies[rng.choice([0x83, 0x84])].append(
                            b"\x40" + rng.randbytes(rng.randrange(0, 60)))
                try:
                    result = fcntl.ioctl(fd, request, data)
                    if request == NEXT:
                        matches += result[0] == MATCH
                except OSError as error:
                    self.assertIn(error.errno, (errno.EINVAL, errno.ENOTTY, errno.EBUSY,
                                                errno.ECANCELED, errno.EPROTO, errno.EOVERFLOW))
                calls += 1
            self.close(fd)
        print(f"{calls} calls, {matches} matches", file=sys.stderr)
        self.assertGreater(calls, 100)
        self.sensor.failure = None  # the garbage also reaches the chip's slots

    def waiter(self, fd):
        """A program that waits for a finger in ELANFP_IOC_NEXT."""
        child = os.fork()
        if child == 0:
            try:
                start(fd, IDENTIFY)
                while True:
                    next_event(fd)
            finally:
                os._exit(1)
        self.close(fd)
        wait_for(lambda: self.chip.waiting, what="the finger wait")
        time.sleep(0.2)
        return child

    def test_killed_program_leaves_no_wait(self):
        for number in (signal.SIGKILL, signal.SIGTERM, signal.SIGSEGV):
            child = self.waiter(self.open())
            begin = time.monotonic()
            os.kill(child, number)
            os.waitpid(child, 0)
            self.assertLess(time.monotonic() - begin, 1)
            self.assertIsNone(self.chip.waiting, "the reader still waits")
        self.close(self.open())

    def test_exit_without_cancel_leaves_no_wait(self):
        fd = self.open()
        start(fd, ENROLL, name=b"evil")
        self.assertEqual(next_event(fd)[0], TOUCH)
        self.assertIsNotNone(self.chip.waiting)
        self.close(fd)
        self.assertIsNone(self.chip.waiting)

    def test_cancel(self):
        fd = self.open()
        for _ in range(5):
            start(fd, IDENTIFY)
            self.assertEqual(next_event(fd)[0], TOUCH)
            threading.Timer(0.15, fcntl.ioctl, (fd, CANCEL)).start()
            begin = time.monotonic()
            self.assertErrno(errno.ECANCELED, next_event, fd)
            self.assertLess(time.monotonic() - begin, 0.6)
            self.assertIsNone(self.chip.waiting)
            self.assertErrno(errno.EINVAL, next_event, fd)

    def test_cancel_while_the_reader_is_slow(self):
        fd = self.open()
        self.chip.delays = {0x04: 3}
        start(fd, IDENTIFY)
        threading.Timer(0.2, fcntl.ioctl, (fd, CANCEL)).start()
        begin = time.monotonic()
        self.assertErrno(errno.ECANCELED, next_event, fd)
        self.assertLess(time.monotonic() - begin, 1.5)
        self.chip.delays = {}
        wait_for(lambda: self.chip.replies[0x83], what="the late reply")
        # It must not count as an answer to anything.
        self.chip.touches = [0xFD]
        start(fd, IDENTIFY)
        self.assertEqual([e[0] for e in finish(fd)], [TOUCH, NO_MATCH, DONE])

    def cancel_during(self, fd, command):
        """Cancels once the reader works on `command`, and returns all events."""
        self.chip.delays = {command: 1.2}
        sent = self.chip.sent(command)

        def cancel():
            wait_for(lambda: self.chip.sent(command) > sent, what=f"command {command:x}")
            fcntl.ioctl(fd, CANCEL)

        thread = threading.Thread(target=cancel)
        thread.start()
        try:
            return finish(fd)
        finally:
            thread.join()
            self.chip.delays = {}

    def test_cancel_too_late(self):
        # What the reader has changed cannot be taken back, so the program must
        # hear about it: a stored finger that nobody knows of would stay there.
        fd = self.open()
        self.chip.touches = [0] * 8
        start(fd, ENROLL, name=b"owner")
        events = self.cancel_during(fd, 0x11)
        self.assertEqual([e[0] for e in events[-2:]], [ENROLLED, DONE])
        self.assertEqual(events[-2][2], b"owner")
        start(fd, DELETE, 0, b"owner")
        self.assertEqual(self.cancel_during(fd, 0x13)[-1][0], DONE)
        self.assertEqual(self.chip.slots, [None] * 5 + [OTHER] + [None] * 4)

    def test_unplug_during_wait(self):
        fd = self.open()
        start(fd, IDENTIFY)
        next_event(fd)
        threading.Timer(0.3, self.sensor.detach).start()
        begin = time.monotonic()
        with self.assertRaises(OSError) as caught:
            next_event(fd)
        self.assertLess(time.monotonic() - begin, 3)
        self.assertEqual(caught.exception.errno, errno.ENODEV)
        wait_for(lambda: not os.path.exists(NODE), what="no node")
        self.assertErrno(errno.ENODEV, start, fd, IDENTIFY)
        self.assertErrno(errno.EINVAL, next_event, fd)
        fcntl.ioctl(fd, CANCEL)
        # A new reader works while the old file is still open.
        self.sensor = plug()
        self.chip = self.sensor.chip
        self.enroll(self.open())

    def test_unbind_and_reset_during_wait(self):
        interface = wait_for(lambda: next(
            (i for i in os.listdir("/sys/bus/usb/drivers/elanfp") if ":" in i), None))
        fd = self.open()
        start(fd, IDENTIFY)
        next_event(fd)
        for name in ("unbind", "bind"):
            with open(f"/sys/bus/usb/drivers/elanfp/{name}", "w") as control:
                control.write(interface)
        self.assertErrno(errno.ENODEV, start, fd, IDENTIFY)
        # The chip did not hear about any of this and still waits.
        self.assertIsNotNone(self.chip.waiting)
        # A touch that answers the old wait must not count for the new one.
        self.chip.touches = [5]
        wait_for(lambda: not self.chip.waiting, what="the old wait to end")
        fresh = self.open()
        start(fresh, IDENTIFY)
        self.assertEqual(next_event(fresh)[0], TOUCH)
        self.assertIsNotNone(self.chip.waiting)
        self.chip.touches = [0xFD]
        self.assertEqual([e[0] for e in finish(fresh)], [NO_MATCH, DONE])

    def test_raw_usb_is_closed(self):
        with open("/sys/bus/usb/devices/" + next(
                d for d in os.listdir("/sys/bus/usb/drivers/usb") if self.is_reader(d)) + "/uevent") as f:
            node = "/dev/" + next(l[8:].strip() for l in f if l.startswith("DEVNAME="))
        raw = os.open(node, os.O_RDWR)
        self.fds.append(raw)
        self.assertErrno(errno.EBUSY, fcntl.ioctl, raw, 0x8004550F, struct.pack("I", 0))

    @staticmethod
    def is_reader(name):
        try:
            with open(f"/sys/bus/usb/devices/{name}/idVendor") as vendor:
                return vendor.read().strip() == "04f3"
        except OSError:
            return False

    def test_wrong_endpoints_are_refused(self):
        unplug(self.sensor)
        self.sensor = sensor.Sensor(PID)
        self.sensor.bad_endpoints = True
        self.sensor.attach()
        time.sleep(1.5)
        self.assertFalse(os.path.exists(NODE))
        self.sensor.detach()
        time.sleep(0.5)
        self.sensor = plug()

    def test_reader_from_outside_is_ignored(self):
        def load(*options):
            subprocess.run(["rmmod", "elanfp"], check=True)
            subprocess.run(["modprobe", "elanfp", *options], check=True)
            subprocess.run(["udevadm", "settle"], check=True)
            return os.path.exists(NODE)

        # The reader itself, the hub it is on, the USB controller of a dock
        for level in range(3):
            with self.subTest(level=level):
                subprocess.run(["modprobe", "mark_external", f"level={level}"], check=True)
                try:
                    self.assertFalse(load())
                    self.assertTrue(load("allow_external=1"))
                finally:
                    subprocess.run(["rmmod", "mark_external"], check=True)
                self.assertTrue(load())
        self.enroll(self.open())

    def test_reload(self):
        fd = self.open()
        busy = subprocess.run(["rmmod", "elanfp"], capture_output=True)
        self.assertNotEqual(busy.returncode, 0)
        self.close(fd)
        for _ in range(15):
            subprocess.run(["rmmod", "elanfp"], check=True)
            self.assertFalse(os.path.exists(NODE))
            subprocess.run(["modprobe", "elanfp"], check=True)
            wait_for(lambda: os.path.exists(NODE), what="node after reload")
        self.enroll(self.open())


def command(*args, touches=None, chip=None, timeout=25, **kwargs):
    if touches is not None:
        chip.touches = list(touches)
    return subprocess.run(args, capture_output=True, text=True, timeout=timeout * SLOW,
                          stdin=subprocess.DEVNULL, **kwargs)


class SystemTest(unittest.TestCase):
    """Everything as install.sh set it up: SELinux enforcing, real services."""

    @classmethod
    def setUpClass(cls):
        cls.sensor = plug()
        cls.chip = cls.sensor.chip
        # Any leftovers would make fprintd wipe first; it does so on an 0c00.
        # One touch for its check whether the finger is known, then eight.
        cls.enrolled = command("fprintd-enroll", "-f", "right-index-finger", "owner",
                               chip=cls.chip, touches=[0xFD] + [0] * 8, timeout=60)

    @classmethod
    def tearDownClass(cls):
        subprocess.run(["systemctl", "stop", "fprintd"])
        unplug(cls.sensor)

    def tearDown(self):
        self.chip.touches = []
        self.assertIsNone(self.sensor.failure)

    def daemon(self):
        return int(subprocess.run(["systemctl", "show", "-P", "MainPID", "fprintd"],
                                  capture_output=True, text=True).stdout)

    def test_1_enrolled(self):
        self.assertIn("enroll-completed", self.enrolled.stdout,
                      self.enrolled.stdout + self.enrolled.stderr)
        listed = command("fprintd-list", "owner").stdout
        self.assertIn("right-index-finger", listed)
        print(listed, file=sys.stderr)

    def test_2_fprintd_is_confined_and_uses_the_driver(self):
        verify = subprocess.Popen(["fprintd-verify", "owner"], stdout=subprocess.DEVNULL)
        wait_for(lambda: self.chip.waiting, 10 * SLOW, "finger wait")
        pid = self.daemon()
        with open(f"/proc/{pid}/attr/current") as label:
            self.assertIn(":fprintd_t:", label.read())
        with open("/sys/fs/selinux/enforce") as enforce:
            self.assertEqual(enforce.read(), "1")
        holders = [os.readlink(f"/proc/{pid}/fd/{f}") for f in os.listdir(f"/proc/{pid}/fd")]
        self.assertIn(NODE, holders)
        self.assertRaises(OSError, os.open, NODE, os.O_RDWR)
        verify.terminate()
        verify.wait()
        wait_for(lambda: not self.chip.waiting, 5, "the reader to stop when the client is gone")
        print("fprintd holds:", sorted({h for h in holders if h.startswith("/dev")}), file=sys.stderr)
        self.assertIn("elanfp_device_t", os.getxattr(NODE, "security.selinux").decode())
        stock = subprocess.run(["rpm", "-V", "libfprint", "fprintd"], capture_output=True, text=True)
        self.assertEqual(stock.stdout, "", "a packaged file was changed")

    def test_3_verify(self):
        good = command("fprintd-verify", "owner", chip=self.chip, touches=[0])
        self.assertIn("verify-match", good.stdout, good.stderr)
        bad = command("fprintd-verify", "owner", chip=self.chip, touches=[0xFD])
        self.assertIn("verify-no-match", bad.stdout, bad.stderr)

    def pam(self, service, user, touches):
        return command("pamtester", service, user, "authenticate", chip=self.chip, touches=touches)

    def test_4_pam(self):
        good = self.pam("fingerprint-auth", "owner", [0])
        self.assertEqual(good.returncode, 0, good.stdout + good.stderr)
        for user, touches in (("owner", [0xFD] * 3), ("guest", [0]), ("root", [0])):
            bad = self.pam("fingerprint-auth", user, touches)
            self.assertNotEqual(bad.returncode, 0, (user, bad.stdout, bad.stderr))

    def test_5_sudo(self):
        def sudo(touches):
            return command("runuser", "-u", "owner", "--", "sudo", "-S", "-k", "id", "-u",
                           chip=self.chip, touches=touches)
        good = sudo([0])
        self.assertEqual((good.returncode, "0" in good.stdout.splitlines()), (0, True), good.stdout)
        bad = sudo([0xFD] * 3)
        self.assertNotEqual(bad.returncode, 0)
        self.assertNotIn("0", bad.stdout.splitlines())

    def test_6_attacks_through_pam(self):
        self.assertEqual(self.pam("fingerprint-auth", "owner", [0]).returncode, 0)
        # A stale "slot 0" reply, with nobody at the sensor until a stranger comes
        with self.sensor.lock:
            self.chip.replies[0x84].append(b"\x40\x00")
        self.assertNotEqual(self.pam("fingerprint-auth", "owner", [0xFD] * 3).returncode, 0)
        # fprintd dies while the reader waits
        verify = subprocess.Popen(["fprintd-verify", "owner"], stdout=subprocess.PIPE,
                                  stderr=subprocess.STDOUT)
        wait_for(lambda: self.chip.waiting, 10 * SLOW, "finger wait")
        os.kill(self.daemon(), signal.SIGKILL)
        verify.kill()  # it waits for ever for a daemon that is gone
        verify.communicate()
        wait_for(lambda: not self.chip.waiting, 2, "the reader to stop")
        self.assertNotEqual(self.pam("fingerprint-auth", "owner", [0xFD] * 3).returncode, 0)
        self.assertEqual(self.pam("fingerprint-auth", "owner", [0]).returncode, 0)

    def test_7_other_users_and_services(self):
        denied = command("runuser", "-u", "guest", "--", "python3", "-c",
                         "import os; os.open('/dev/elanfp', os.O_RDWR)")
        self.assertIn("PermissionError", denied.stderr)
        for call in (("fprintd-enroll", "guest"), ("fprintd-verify", "owner"),
                     ("fprintd-delete", "owner")):
            result = command("runuser", "-u", "guest", "--", *call, chip=self.chip, touches=[0] * 9)
            self.assertNotEqual(result.returncode, 0, (call, result.stdout))
        self.assertIsNotNone(self.chip.slots[0])

        selinux = ctypes.CDLL("libselinux.so.1")
        def allowed(domain):
            return selinux.selinux_check_access(
                f"system_u:system_r:{domain}:s0".encode(),
                b"system_u:object_r:elanfp_device_t:s0", b"chr_file", b"open", None) == 0
        self.assertTrue(allowed("fprintd_t"))
        table = {d: allowed(d) for d in ("sshd_t", "httpd_t", "xdm_t", "systemd_logind_t",
                                         "NetworkManager_t", "colord_t", "cupsd_t")}
        print("other services allowed by SELinux:", table, file=sys.stderr)
        self.assertFalse(any(table.values()), table)

    def test_8_reader_comes_back(self):
        unplug(self.sensor)
        slots = self.chip.slots
        type(self).sensor = plug()
        type(self).chip = self.sensor.chip
        self.chip.slots = slots
        good = command("fprintd-verify", "owner", chip=self.chip, touches=[0])
        self.assertIn("verify-match", good.stdout, good.stdout + good.stderr)

    def test_9_delete(self):
        gone = command("fprintd-delete", "owner")
        self.assertEqual(gone.returncode, 0, gone.stdout + gone.stderr)
        self.assertEqual(self.chip.slots, [None] * 10)
        self.assertNotEqual(self.pam("fingerprint-auth", "owner", [0]).returncode, 0)


def driver_tests():
    import libfprint_test
    from gi.repository import FPrint

    class KernelDriverTest(libfprint_test.DriverTest):
        @classmethod
        def setUpClass(cls):
            cls.usb = plug()
            cls.chip = cls.usb.chip
            cls.context = FPrint.Context()
            cls.device = cls.context.get_devices()[0]

        @classmethod
        def tearDownClass(cls):
            # The reader goes away when this program ends. If it did so before,
            # libusb would crash at the end, also with a libfprint that has no
            # driver for the reader.
            pass

    return KernelDriverTest


if __name__ == "__main__":
    cases = {"driver": driver_tests, "kernel": lambda: KernelTest, "system": lambda: SystemTest}
    suite = unittest.defaultTestLoader.loadTestsFromTestCase(cases[sys.argv[1]]())
    result = unittest.TextTestRunner(verbosity=2, durations=4).run(suite)
    sys.exit(not result.wasSuccessful())
