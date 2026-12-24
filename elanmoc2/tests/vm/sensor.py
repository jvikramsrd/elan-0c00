# SPDX-License-Identifier: LGPL-2.1-or-later
"""A simulated reader on a virtual USB port, for a kernel with vhci_hcd.

Speaks USB/IP to the kernel over a socket pair. The chip is the same as in
simulated_device.py; it does not know it is talking to a kernel driver.
"""
import ast, os, socket, struct, threading, time

SRC = os.path.join(os.path.dirname(os.path.abspath(__file__)), "simulated_device.py")
VHCI = "/sys/devices/platform/vhci_hcd.0/"

def load_chip(is_0c00):
    tree = ast.parse(open(SRC).read())
    node = next(n for n in tree.body if isinstance(n, ast.ClassDef) and n.name == "Chip")
    names = {"IS_0C00": is_0c00}
    exec(compile(ast.Module([node], []), SRC, "exec"), names)
    return names["Chip"]

class Sensor:
    def __init__(self, pid=0x0C00):
        self.pid = pid
        self.chip = load_chip(pid == 0x0C00)()
        self.lock = threading.RLock()
        self.failure = None
        self.port = None
        self.reply_on_timeout = None

    # Descriptors as on the real 0c00: one vendor interface, four bulk pairs.
    def descriptor(self, kind, index):
        if kind == 1:
            return struct.pack("<BBHBBBBHHHBBBB", 18, 1, 0x200, 0, 0, 0, 64, 0x04F3, self.pid, 0x0283, 1, 2, 0, 1)
        if kind == 2:
            eps = [0x01, 0x81, 0x02, 0x82, 0x03, 0x83, 0x04, 0x84]
            if getattr(self, "bad_endpoints", False):
                eps = [0x01, 0x81]
            body = struct.pack("BBBBBBBBB", 9, 4, 0, 0, len(eps), 0xFF, 0, 0, 0)
            for ep in eps:
                body += struct.pack("<BBBBHB", 7, 5, ep, 2, 64, 1)
            return struct.pack("<BBHBBBBB", 9, 2, 9 + len(body), 1, 1, 0, 0xA0, 50) + body
        if kind == 3:
            if index == 0:
                return b"\x04\x03\x09\x04"
            text = {1: "ELAN", 2: "ELAN:ARM-M4"}.get(index, "x").encode("utf-16-le")
            return bytes([len(text) + 2, 3]) + text
        return None

    def attach(self):
        kernel, ours = socket.socketpair(socket.AF_UNIX, socket.SOCK_STREAM)
        self.sock = ours
        self.pending = []
        free = next(l.split()[1] for l in open(VHCI + "status").read().splitlines()[1:]
                    if l.split()[0] == "hs" and l.split()[2] == "004")
        self.port = int(free)
        self.running = True
        threading.Thread(target=self.serve, args=(ours,), daemon=True).start()
        threading.Thread(target=self.pump, args=(ours,), daemon=True).start()
        # speed 2: full speed
        open(VHCI + "attach", "w").write(f"{self.port} {kernel.fileno()} 65538 2")
        kernel.close()

    def detach(self):
        self.running = False
        try:
            open(VHCI + "detach", "w").write(str(self.port))
        except OSError:
            pass
        self.sock.close()

    def reply(self, sock, seq, status, data=b"", length=None):
        head = struct.pack(">IIIII", 3, seq, 0, 0, 0)
        head += struct.pack(">iiiii", status, len(data) if length is None else length, 0, 0, 0) + bytes(8)
        try:
            sock.sendall(head + data)
        except OSError:
            pass

    def read(self, sock, n):
        data = b""
        while len(data) < n:
            part = sock.recv(n - len(data))
            if not part:
                raise EOFError
            data += part
        return data

    def serve(self, sock):
        try:
            while True:
                head = self.read(sock, 48)
                command, seq, _dev, direction, ep = struct.unpack(">IIIII", head[:20])
                if command == 1:
                    _flags, length = struct.unpack(">Ii", head[20:28])
                    data = self.read(sock, length) if direction == 0 and length > 0 else b""
                    with self.lock:
                        self.submit(sock, seq, direction, ep, length, head[40:48], data)
                elif command == 2:
                    victim, = struct.unpack(">I", head[20:24])
                    with self.lock:
                        found = [p for p in self.pending if p[0] == victim]
                        self.pending = [p for p in self.pending if p[0] != victim]
                        if found and found[0][1:] == (0x84, 2) and self.reply_on_timeout:
                            # The reply crosses the kernel's cancel on its way.
                            self.reply(sock, victim, 0, self.reply_on_timeout)
                            self.reply_on_timeout = None
                            self.chip.waiting = None
                            found = []
                    sock.sendall(struct.pack(">IIIIIi", 4, seq, 0, 0, 0, -104 if found else 0) + bytes(24))
        except (EOFError, OSError):
            pass

    def submit(self, sock, seq, direction, ep, length, setup, data):
        if ep == 0:
            kind, request, value, index, size = struct.unpack("<BBHHH", setup)
            if kind & 0x80 and request == 6:
                answer = self.descriptor(value >> 8, value & 0xFF)
                return self.reply(sock, seq, -32) if answer is None else self.reply(sock, seq, 0, answer[:size])
            if kind & 0x80:
                return self.reply(sock, seq, 0, bytes(min(size, 2)))
            return self.reply(sock, seq, 0)
        if direction == 0:
            if ep != 1:
                return self.reply(sock, seq, -32)
            try:
                if self.chip.abort_fails and self.chip.waiting and data[2:3] == b"\x02":
                    return self.reply(sock, seq, -32)
                self.chip.command(data)
            except Exception as error:
                self.failure = error
            return self.reply(sock, seq, 0, length=length)
        self.pending.append((seq, 0x80 | ep, length))

    def pump(self, sock):
        while self.running:
            with self.lock:
                if self.chip.stalls and any(p[1] == 0x84 for p in self.pending):
                    self.chip.stalls -= 1
                    time.sleep(0.12)  # a busy computer: the time runs out first
                    continue
                self.chip.touch_if_ready()
                for entry in list(self.pending):
                    queue = self.chip.replies.get(entry[1])
                    if queue:
                        data = queue.pop(0)
                        self.pending.remove(entry)
                        if len(data) > entry[2]:
                            self.reply(sock, entry[0], -75, data[:entry[2]])
                        else:
                            self.reply(sock, entry[0], 0, data)
            time.sleep(0.001)
