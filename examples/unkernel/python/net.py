"""The guest's network and shared directories for the Python host.

Both run wasm modules converted by dewasm: slirp for TCP/IP, and kw9p for vsock and 9p.
Only one kernel task runs at a time, so neither module needs a thread of its own.
The host's wait selects on slirp's sockets, then calls the module.
"""

import errno
import ipaddress
import random
import socket
import time

M32 = 0xFFFFFFFF
M64 = 0xFFFFFFFFFFFFFFFF
FAILED = M32
ERROR = 0xFFFFFFFE

KIND_TCP = 0
KIND_UDP = 1
KIND_ICMP = 2
LISTENER = 3


def mono_ms():
    return time.monotonic_ns() // 1_000_000


class Sock:
    """A host socket; a readiness flag is set while the module waits for that readiness."""

    def __init__(self, sock, kind, status, want_read, want_write, dst=None):
        self.sock = sock
        self.kind = kind
        self.status = status
        self.want_read = want_read
        self.want_write = want_write
        self.dst = dst


class SlirpNet:
    """Runs the slirp module as the guest's network, giving it non-blocking sockets."""

    GUEST_MAC = bytes([0x52, 0x54, 0x00, 0x12, 0x34, 0x56])
    IMPORTS = {"sock_open", "sock_status", "sock_send", "sock_recv", "sock_shutdown", "sock_close",
               "sock_listen", "sock_accept"}

    def __init__(self, module, forwards):
        self.socks = {}
        self.next_id = 0
        self.start = mono_ms()
        self.deadline = None
        self.inst = module.slirp({"slirp_host": self})
        self.buf = self.inst.invoke("slirp_buf")
        self.inst.invoke("slirp_init", host_resolver(), random.getrandbits(64), 0)
        for host_port, guest_port in forwards:
            if self.inst.invoke("slirp_forward", host_port, guest_port) == M32:
                raise RuntimeError("slirp: cannot listen on 127.0.0.1:%d" % host_port)

    def wasm_import(self, name):
        return getattr(self, name) if name in self.IMPORTS else None

    @property
    def mem(self):
        return self.inst.memory.data

    def send_frame(self, frame):
        """Takes a frame the guest sent and returns the frames for the guest."""
        self.mem[self.buf:self.buf + len(frame)] = frame
        self.inst.invoke("slirp_input", len(frame))
        return self.run()

    def wanted(self):
        """The sockets to wait on, as (readers, writers)."""
        readers = [s.sock for s in self.socks.values() if s.want_read]
        writers = [s.sock for s in self.socks.values() if s.want_write]
        return readers, writers

    def timeout(self):
        """Seconds until the module is due, or None."""
        return None if self.deadline is None else max(self.deadline - mono_ms(), 0) / 1000

    def ready(self, readers, writers):
        """Takes what the wait found ready; returns the frames for the guest."""
        any_ready = False
        for s in self.socks.values():
            if s.want_read and s.sock in readers:
                s.want_read = False
                any_ready = True
            if s.want_write and s.sock in writers:
                s.want_write = False
                any_ready = True
                if s.status == 0:
                    ok = s.sock.getsockopt(socket.SOL_SOCKET, socket.SO_ERROR) == 0
                    s.status = 1 if ok else FAILED
                    s.want_read = ok
        if any_ready or (self.deadline is not None and mono_ms() >= self.deadline):
            return self.run()
        return []

    def run(self):
        delay = self.inst.invoke("slirp_poll", mono_ms() - self.start)
        self.deadline = None if delay == M64 else mono_ms() + delay
        frames = []
        while True:
            n = self.inst.invoke("slirp_output")
            if n == M32:
                return frames
            frames.append(bytes(self.mem[self.buf:self.buf + n]))

    def add(self, s):
        self.next_id += 1
        self.socks[self.next_id] = s
        return self.next_id

    def sock_open(self, kind, ip, port):
        addr = str(ipaddress.IPv4Address(ip))
        sock = None
        try:
            if kind == KIND_TCP:
                sock = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
                sock.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
                sock.setblocking(False)
                err = sock.connect_ex((addr, port))
                if err == errno.EINPROGRESS:
                    return self.add(Sock(sock, kind, 0, False, True))
                if err != 0:
                    sock.close()
                    return FAILED
                return self.add(Sock(sock, kind, 1, True, False))
            if kind == KIND_UDP:
                sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
                sock.setblocking(False)
                sock.connect((addr, port))
                return self.add(Sock(sock, kind, 1, True, False))
            if kind == KIND_ICMP:
                # An unprivileged ICMP socket may see replies meant for others.
                # `dst` filters them.
                sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM, socket.IPPROTO_ICMP)
                sock.setblocking(False)
                return self.add(Sock(sock, kind, 1, True, False, addr))
        except OSError:
            if sock is not None:
                sock.close()
        return FAILED

    def sock_listen(self, port):
        try:
            sock = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
            sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
            sock.bind(("127.0.0.1", port))
            sock.listen(128)
            sock.setblocking(False)
        except OSError:
            return FAILED
        return self.add(Sock(sock, LISTENER, 1, True, False))

    def sock_accept(self, h):
        s = self.socks[h]
        try:
            conn, _ = s.sock.accept()
        except BlockingIOError:
            s.want_read = True
            return FAILED
        conn.setblocking(False)
        conn.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
        return self.add(Sock(conn, KIND_TCP, 1, True, False))

    def sock_status(self, h):
        return self.socks[h].status

    def sock_send(self, h, ptr, length):
        s = self.socks[h]
        data = bytes(self.mem[ptr:ptr + length])
        try:
            if s.kind == KIND_TCP:
                try:
                    n = s.sock.send(data)
                except BlockingIOError:
                    s.want_write = True
                    return 0
                if n < length:
                    s.want_write = True
                return n
            if s.kind == KIND_ICMP:
                s.sock.sendto(data, (s.dst, 0))
            else:
                s.sock.send(data)
            return length
        except OSError:
            return FAILED

    def sock_recv(self, h, ptr, size):
        s = self.socks[h]
        try:
            while True:
                try:
                    if s.kind == KIND_TCP:
                        data = s.sock.recv(size)
                        if not data:
                            return M32
                    else:
                        data, source = s.sock.recvfrom(size)
                except BlockingIOError:
                    s.want_read = True
                    return 0
                if s.kind == KIND_ICMP:
                    if source[0] != s.dst:
                        continue
                    # macOS gives the IP header along with the ICMP message.
                    if data and data[0] >> 4 == 4:
                        data = data[(data[0] & 0x0F) * 4:]
                self.mem[ptr:ptr + len(data)] = data
                return len(data)
        except OSError:
            return ERROR

    def sock_shutdown(self, h):
        try:
            self.socks[h].sock.shutdown(socket.SHUT_WR)
        except OSError:
            pass

    def sock_close(self, h):
        s = self.socks.pop(h, None)
        if s is not None:
            s.sock.close()


def host_resolver():
    try:
        with open("/etc/resolv.conf") as f:
            for line in f:
                fields = line.split()
                if len(fields) >= 2 and fields[0] == "nameserver":
                    try:
                        return int(ipaddress.IPv4Address(fields[1]))
                    except ValueError:
                        continue
    except OSError:
        pass
    return 0x01010101


class Share:
    """Runs the kw9p module as the guest's vsock peer; dewasm's WASI runtime does its file access.

    Every call answers at once, so the guest's own thread calls the module directly.
    """

    def __init__(self, module, dirs):
        preopens = {"/" + name: path for name, path, _ in dirs}
        env = {"KW9P_READONLY": ",".join(name for name, _, read_only in dirs if read_only)}
        self.inst = module.kw9p({}, ["kw9p"], env, preopens)
        self.inst.invoke("_initialize")
        self.buf = self.inst.invoke("kw9p_buf")

    def init(self, guest_cid, rx_max):
        self.inst.invoke("kw9p_init", guest_cid, rx_max)

    def input(self, packet):
        """Takes a packet from the guest: the 44-byte header, then the payload."""
        self.inst.memory.data[self.buf:self.buf + len(packet)] = packet
        self.inst.invoke("kw9p_input", len(packet))

    def pending(self):
        """The length of the next packet for the guest, or 0."""
        return self.inst.invoke("kw9p_pending")

    def recv(self):
        """The next packet for the guest, or None."""
        n = self.inst.invoke("kw9p_output")
        return None if n == M32 else bytes(self.inst.memory.data[self.buf:self.buf + n])
