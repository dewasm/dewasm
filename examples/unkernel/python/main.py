"""Boots the dewasm Python conversion of `unkernel.wasm`.

Usage: `python3 main.py BOOT_DIR [MEMORY_MIB]`

`BOOT_DIR` holds the boot sections that `examples/apps/setup.sh` extracts.
The host mirrors the JS host of unkernel 0.3.0 (`dist/_chunks/core.mjs`).
Each kernel task runs on a thread of its own; one runs at a time, handed over by queues.
"""

import os
import queue
import select
import signal
import struct
import sys
import termios
import threading
import time
import tty

boot_dir = sys.argv[1]
memory_mib = int(sys.argv[2]) if len(sys.argv) > 2 else 128
sys.setrecursionlimit(1_000_000)
# A kernel task's calls nest deeply; each Python call of the converted code takes C stack too.
threading.stack_size(512 << 20)

import unkernel_gen as K  # noqa: E402

M32 = 0xFFFFFFFF
M64 = 0xFFFFFFFFFFFFFFFF
ENODEV = 19
T0 = time.monotonic()


def neg32(v):
    return -v & M32


def neg64(v):
    return -v & M64


class Console:
    PROMPT_ENDINGS = (b"# ", b"$ ", "⇒ ".encode())
    # Ctrl-] leaves the session, as in the JavaScript host and telnet.
    CTRL_CLOSE_BRACKET = b"\x1d"

    def __init__(self, script, terminal):
        """With a script, standard input is ignored: each line is typed after a shell prompt."""
        self.queued = bytearray()
        self.open = script is None
        self.script = script.splitlines(keepends=True) if script else []
        self.tail = b""
        self.typed = False
        self.prompts = 0
        self.terminal = terminal

    def on_output(self, data):
        if not self.script:
            return
        self.tail = (self.tail + data)[-64:]
        shown = __import__("re").sub(rb"\x1b\[[0-9;?]*[A-Za-z]", b"", self.tail)
        if not shown.endswith(self.PROMPT_ENDINGS):
            return
        self.prompts += 1
        if self.prompts == 1:
            print("[host] first prompt at %.2f s" % (time.monotonic() - T0), file=sys.stderr)
        self.tail = b""
        self.queued += self.script.pop(0).encode()
        self.typed = True

    def take_typed(self):
        typed, self.typed = self.typed, False
        return typed

    def read_available(self):
        """Moves whatever input has arrived into the queue; True when some did."""
        chunk = os.read(0, 65536)
        if not chunk:
            self.open = False
            return False
        if self.terminal is not None and self.CTRL_CLOSE_BRACKET in chunk:
            self.terminal.restore()
            sys.stderr.write("\r\n[host] Ctrl-] pressed, exiting\r\n")
            os._exit(0)
        self.queued += chunk
        return True

    def take(self, n):
        got = bytes(self.queued[:n])
        del self.queued[:n]
        return got


class Terminal:
    """Standard input in raw mode, so the guest's line discipline does the editing."""

    def __init__(self):
        self.saved = termios.tcgetattr(0)
        tty.setraw(0)
        # A window size change writes a byte here, so the host's wait wakes for it.
        self.winch_r, self.winch_w = os.pipe()
        os.set_blocking(self.winch_w, False)
        signal.signal(signal.SIGWINCH, lambda *_: os.write(self.winch_w, b"."))
        # A signal that ends the host first gives the terminal its settings back.
        for sig in (signal.SIGTERM, signal.SIGHUP, signal.SIGINT):
            signal.signal(sig, self.stop)

    def stop(self, sig, _frame):
        self.restore()
        sys.stderr.write("\r\n[host] %s, exiting\n" % signal.Signals(sig).name)
        os._exit(128 + sig)

    def size(self):
        cols, rows = os.get_terminal_size(0)
        return (min(rows, 0xFFFF) << 16) | min(cols, 0xFFFF) if rows and cols else None

    def restore(self):
        termios.tcsetattr(0, termios.TCSADRAIN, self.saved)


class Host:
    CLOCK_REALTIME = 0
    EVENTTYPE_CLOCK = 0
    EVENTTYPE_FD_READ = 1
    EVENTTYPE_FD_WRITE = 2
    SUBCLOCK_ABSTIME = 1
    ERRNO_AGAIN = 6
    ERRNO_BADF = 8
    ERRNO_INVAL = 28
    ERRNO_NOENT = 44
    ERRNO_NOTDIR = 54
    ERRNO_ROFS = 69
    IRQ_CONSOLE = 2
    IRQ_NET = 4
    IRQ_VSOCK = 1 << 6
    VSOCK_HEADER = 44

    # Every other driver reports that its device is missing; `None` is a call with no result.
    ABSENT = {
        "wasm_driver_fb_init": neg64(ENODEV), "wasm_driver_fb_mode": (1024 << 16) | 768,
        "wasm_driver_fb_attach": neg32(ENODEV), "wasm_driver_virtio_init": 0,
        "wasm_driver_virtio_set_features": neg32(ENODEV), "wasm_driver_virtio_queue_set": neg32(ENODEV),
        "wasm_driver_serial_init": neg32(ENODEV), "wasm_driver_serial_read": neg32(ENODEV),
        "wasm_driver_serial_write": neg32(ENODEV), "wasm_driver_serial_open": neg32(ENODEV),
        "wasm_driver_shm_init": neg32(ENODEV), "wasm_driver_usb_init": neg32(ENODEV),
        "wasm_driver_usb_port_op": neg32(ENODEV), "wasm_driver_usb_submit": neg32(ENODEV),
        "wasm_driver_input_init": neg64(ENODEV), "wasm_driver_camera_init": neg64(ENODEV),
        "wasm_driver_bt_init": neg32(ENODEV), "wasm_driver_bt_info": neg32(ENODEV),
        "wasm_driver_bt_open": neg32(ENODEV), "wasm_driver_bt_send": neg32(ENODEV),
        "wasm_driver_sound_init": neg64(ENODEV), "kw_host_jit_compile": neg32(ENODEV),
        "wasm_snapshot_point": neg32(16),
    }

    def __init__(self, args, files, console, disks, net, share, terminal, memory):
        self.args = [a.encode() + b"\0" for a in args]
        self.files = files
        self.console = console
        self.disks = disks
        self.net = net
        self.net_rx = []
        self.share = share
        self.terminal = terminal
        self.console_size = terminal.size() if terminal else None
        self.m = memory.data
        self.fds = {0: ["stdin"], 1: ["stdout"], 2: ["stderr"], 3: ["dir"]}
        self.stderr = b""
        self.mono_base = time.monotonic_ns()
        self.inst = None
        self.irq_addr = None
        self.parked = {}
        self.current = queue.SimpleQueue()
        self.done = queue.SimpleQueue()
        self.stats = {"switches": 0, "idles": 0, "yields": 0, "idle_s": 0.0}

    def wasm_import(self, name):
        if name in self.ABSENT:
            value = self.ABSENT[name]
            return lambda *_: value
        f = getattr(self, name, None)
        if f is not None:
            return f
        if name.startswith(("wasm_driver_", "kw_host_")):
            return lambda *_: 0
        # Any other WASI function falls back to the module's own runtime.
        return None

    # Memory

    def u32(self, a):
        return struct.unpack_from("<I", self.m, a)[0]

    def set_u32(self, a, v):
        struct.pack_into("<I", self.m, a, v & M32)

    def u64(self, a):
        return struct.unpack_from("<Q", self.m, a)[0]

    def set_u64(self, a, v):
        struct.pack_into("<Q", self.m, a, v & M64)

    def bytes(self, a, n):
        return bytes(self.m[a:a + n])

    def put(self, a, data):
        self.m[a:a + len(data)] = data

    def raise_irq(self, bits):
        if self.irq_addr is None:
            self.irq_addr = self.inst.global_get("wasm_host_irqs")
        self.set_u32(self.irq_addr, self.u32(self.irq_addr) | bits)

    # Waiting

    def pump(self, timeout):
        """Waits at most timeout seconds for console input, a window size change, or the network.

        What arrived is announced to the kernel through the IRQ word; True when anything did.
        """
        if self.console.take_typed():
            self.raise_irq(self.IRQ_CONSOLE)
            return True
        readers = []
        if self.console.open:
            readers.append(0)
        if self.terminal:
            readers.append(self.terminal.winch_r)
        writers = []
        if self.net:
            r, w = self.net.wanted()
            readers += r
            writers += w
            t = self.net.timeout()
            if t is not None and t < timeout:
                timeout = t
        if not readers and not writers:
            if timeout > 0:
                time.sleep(timeout)
            ready_r, ready_w = [], []
        else:
            try:
                ready_r, ready_w, _ = select.select(readers, writers, [], timeout)
            except InterruptedError:
                ready_r, ready_w = [], []
        got = False
        if 0 in ready_r and self.console.read_available():
            self.raise_irq(self.IRQ_CONSOLE)
            got = True
        if self.terminal and self.terminal.winch_r in ready_r:
            os.read(self.terminal.winch_r, 64)
            size = self.terminal.size()
            if size and size != self.console_size:
                self.console_size = size
                self.raise_irq(self.IRQ_CONSOLE)
                got = True
        if self.net:
            got |= self.deliver(self.net.ready(ready_r, ready_w))
        return got

    def deliver(self, frames):
        if not frames:
            return False
        self.net_rx += frames
        self.raise_irq(self.IRQ_NET)
        return True

    def mono_ns(self):
        return time.monotonic_ns() - self.mono_base

    def clock_ns(self, clock):
        return time.time_ns() if clock == self.CLOCK_REALTIME else self.mono_ns()

    def iovecs(self, iovs, n):
        return [(self.u32(iovs + 8 * i), self.u32(iovs + 8 * i + 4)) for i in range(n)]

    # wasi_snapshot_preview1

    def args_sizes_get(self, argc, size):
        self.set_u32(argc, len(self.args))
        self.set_u32(size, sum(len(a) for a in self.args))
        return 0

    def args_get(self, argv, out):
        for i, a in enumerate(self.args):
            self.set_u32(argv + 4 * i, out)
            self.put(out, a)
            out += len(a)
        return 0

    def clock_time_get(self, clock, _precision, out):
        if clock > 3:
            return self.ERRNO_INVAL
        if clock != self.CLOCK_REALTIME:
            self.pump(0)
        self.set_u64(out, self.clock_ns(clock))
        return 0

    def random_get(self, ptr, length):
        self.put(ptr, os.urandom(length))
        return 0

    def fd_write(self, fd, iovs, n, nwritten):
        kind = self.fds.get(fd, [None])[0]
        if kind not in ("stdout", "stderr"):
            return self.ERRNO_BADF
        total = 0
        for p, length in self.iovecs(iovs, n):
            if not length:
                continue
            data = self.bytes(p, length)
            if kind == "stdout":
                os.write(1, data)
                self.console.on_output(data)
            else:
                self.stderr = (self.stderr + data)[-4096:]
            total += length
        self.set_u32(nwritten, total)
        return 0

    def fd_read(self, fd, iovs, n, nread):
        f = self.fds.get(fd)
        if f is None:
            return self.ERRNO_BADF
        total = 0
        if f[0] == "stdin":
            for p, length in self.iovecs(iovs, n):
                got = self.console.take(length)
                self.put(p, got)
                total += len(got)
                if len(got) < length:
                    break
            if total == 0 and n > 0:
                return self.ERRNO_AGAIN
        elif f[0] == "file":
            data = f[1]
            for p, length in self.iovecs(iovs, n):
                take = min(length, len(data) - f[2])
                self.put(p, data[f[2]:f[2] + take])
                f[2] += take
                total += take
                if take < length:
                    break
        else:
            return self.ERRNO_BADF
        self.set_u32(nread, total)
        return 0

    def fd_close(self, fd):
        if self.fds.get(fd, [None])[0] != "file":
            return self.ERRNO_BADF
        del self.fds[fd]
        return 0

    def fd_filestat_get(self, fd, out):
        f = self.fds.get(fd)
        if f is None:
            return self.ERRNO_BADF
        self.put(out, b"\0" * 64)
        self.m[out + 16] = {"file": 4, "dir": 3}.get(f[0], 2)
        self.set_u64(out + 24, 1)
        if f[0] == "file":
            self.set_u64(out + 32, len(f[1]))
        return 0

    def fd_prestat_get(self, fd, out):
        if self.fds.get(fd, [None])[0] != "dir":
            return self.ERRNO_BADF
        self.set_u32(out, 0)
        self.set_u32(out + 4, 1)
        return 0

    def fd_prestat_dir_name(self, fd, path, length):
        if self.fds.get(fd, [None])[0] != "dir":
            return self.ERRNO_BADF
        self.put(path, b"/"[:length])
        return 0

    def path_open(self, dirfd, _dirflags, path, path_len, oflags, _rb, _ri, _fdflags, opened):
        d = self.fds.get(dirfd)
        if d is None:
            return self.ERRNO_BADF
        if d[0] != "dir":
            return self.ERRNO_NOTDIR
        if oflags & 9:
            return self.ERRNO_ROFS
        name = self.bytes(path, path_len).decode().lstrip("./")
        data = self.files.get(name)
        if data is None:
            return self.ERRNO_NOENT
        if oflags & 2:
            return self.ERRNO_NOTDIR
        fd = 4
        while fd in self.fds:
            fd += 1
        self.fds[fd] = ["file", data, 0]
        self.set_u32(opened, fd)
        return 0

    def subscriptions(self, inp, n):
        subs = []
        for i in range(n):
            b = inp + 48 * i
            sub = {"userdata": self.u64(b), "tag": self.m[b + 8]}
            if sub["tag"] == self.EVENTTYPE_CLOCK:
                sub["clock"] = self.u32(b + 16)
                timeout = self.u64(b + 24)
                absolute = struct.unpack_from("<H", self.m, b + 40)[0] & self.SUBCLOCK_ABSTIME
                sub["deadline"] = timeout if absolute else self.clock_ns(sub["clock"]) + timeout
            else:
                sub["fd"] = self.u32(b + 16)
            subs.append(sub)
        return subs

    def ready(self, subs):
        events = []
        for s in subs:
            ev = {"userdata": s["userdata"], "type": s["tag"], "error": 0, "nbytes": 0}
            if s["tag"] == self.EVENTTYPE_CLOCK:
                if self.clock_ns(s["clock"]) >= s["deadline"]:
                    events.append(ev)
                continue
            f = self.fds.get(s["fd"])
            if f is None or f[0] == "dir":
                ev["error"] = self.ERRNO_BADF
            elif s["tag"] == self.EVENTTYPE_FD_READ:
                if f[0] == "stdin":
                    if not self.console.queued:
                        continue
                    ev["nbytes"] = len(self.console.queued)
                elif f[0] == "file":
                    ev["nbytes"] = len(f[1]) - f[2]
                else:
                    ev["error"] = self.ERRNO_BADF
            elif s["tag"] != self.EVENTTYPE_FD_WRITE or f[0] == "stdin":
                ev["error"] = self.ERRNO_BADF
            events.append(ev)
        return events

    def write_events(self, out, nevents, events):
        for i, ev in enumerate(events):
            b = out + 32 * i
            self.put(b, b"\0" * 32)
            self.set_u64(b, ev["userdata"])
            struct.pack_into("<H", self.m, b + 8, ev["error"])
            self.m[b + 10] = ev["type"]
            self.set_u64(b + 16, ev["nbytes"])
        self.set_u32(nevents, len(events))

    def poll_oneoff(self, inp, out, nsubs, nevents):
        """The kernel's idle loop: sleep until a clock deadline passes or something arrives."""
        if nsubs == 0:
            return self.ERRNO_INVAL
        self.stats["idles"] += 1
        subs = self.subscriptions(inp, nsubs)
        while True:
            now = self.ready(subs)
            if now:
                self.write_events(out, nevents, now)
                return 0
            waits = [s["deadline"] - self.clock_ns(s["clock"]) for s in subs if s["tag"] == self.EVENTTYPE_CLOCK]
            wait = max(min(waits), 0) / 1e9 if waits else 60.0
            slept_from = time.monotonic()
            got = self.pump(wait)
            self.stats["idle_s"] += time.monotonic() - slept_from
            if got:
                self.write_events(out, nevents, self.ready(subs))
                return 0

    def sched_yield(self):
        self.stats["yields"] += 1
        self.pump(0)
        return 0

    def proc_exit(self, code):
        raise K.unkernelRt.Exit(code)

    # unkernel

    def spawn(self, body):
        def run():
            try:
                body()
            except BaseException as e:  # noqa: BLE001
                self.done.put(e)

        threading.Thread(target=run, daemon=True).start()

    def wasm_switch_to(self, prev, nxt, is_new, prev_dead):
        """Parks the running task as prev and runs nxt; returns the task that switches back here.

        A new task starts ret_from_fork(prev, nxt) on a thread of its own.
        """
        self.stats["switches"] += 1
        me = self.current
        if not prev_dead:
            self.parked[prev] = me
        if is_new:
            self.parked.pop(nxt, None)
            self.current = queue.SimpleQueue()

            def task():
                self.inst.invoke("ret_from_fork", prev, nxt)
                raise RuntimeError("task returned from ret_from_fork")

            self.spawn(task)
        else:
            target = self.parked.pop(nxt, None)
            if target is None:
                raise RuntimeError("switch to unknown task 0x%x" % nxt)
            self.current = target
            target.put(prev)
        if prev_dead:
            threading.Event().wait()
        return me.get() & M64

    def wasm_dump_stacktrace(self, out, _max):
        self.m[out] = 0

    def wasm_driver_console_size(self):
        return self.console_size or ((24 << 16) | 80)

    def wasm_driver_block_info(self, dev, info):
        if dev >= len(self.disks):
            return neg32(ENODEV)
        fd, read_only = self.disks[dev]
        self.set_u64(info, os.fstat(fd).st_size)
        self.set_u32(info + 8, 1 if read_only else 2)
        self.set_u32(info + 12, 512)
        return 0

    def wasm_driver_block_reap(self):
        return 0

    def wasm_driver_block_submit(self, req):
        """Every request completes before submit returns, so nothing is ever left to reap."""
        dev, op = self.u32(req), self.u32(req + 4)
        off = self.u64(req + 8) * 512
        nseg = self.u32(req + 24)
        if dev >= len(self.disks):
            return neg32(ENODEV)
        fd, read_only = self.disks[dev]
        segs = [(self.u64(req + 32 + 16 * i), self.u64(req + 40 + 16 * i)) for i in range(nseg)]
        if op == 0:
            for a, length in segs:
                self.put(a, os.pread(fd, length, off))
                off += length
        elif op == 1:
            if read_only:
                return neg32(30)
            for a, length in segs:
                os.pwrite(fd, self.bytes(a, length), off)
                off += length
        elif op == 2:
            if not read_only:
                os.fsync(fd)
        else:
            return neg32(95)
        return 0

    def wasm_driver_net_init(self, mac):
        if self.net is None:
            return neg64(1)
        self.put(mac, self.net.GUEST_MAC)
        return 0

    def wasm_driver_net_rx_len(self):
        if not self.net_rx:
            self.pump(0)
        return len(self.net_rx[0]) if self.net_rx else 0

    def wasm_driver_net_recv(self, at, size):
        if not self.net_rx:
            return 0
        frame = self.net_rx.pop(0)
        if at:
            self.put(at, frame[:size])
        return len(frame)

    def wasm_driver_net_send(self, at, length):
        if self.net is None:
            return neg64(ENODEV)
        self.deliver(self.net.send_frame(self.bytes(at, length)))
        return length

    def wasm_driver_vsock_init(self, guest_cid, rx_max):
        if self.share is None:
            return neg32(ENODEV)
        self.share.init(guest_cid, rx_max)
        return 0

    def wasm_driver_vsock_send(self, header, data, length):
        self.share.input(self.bytes(header, self.VSOCK_HEADER) + self.bytes(data, length))
        if self.share.pending():
            self.raise_irq(self.IRQ_VSOCK)
        return 0

    def wasm_driver_vsock_rx_len(self):
        return self.share.pending() if self.share else 0

    def wasm_driver_vsock_recv(self, at, size):
        packet = self.share.recv()
        if packet is None:
            return 0
        if at:
            self.put(at, packet[:size])
        return len(packet)

    def wasm_driver_vsock_keep(self, _guest_port, _host_port):
        """Only a snapshot keeps connections, and this host takes none."""
        return 0

    def kw_host_jit_caps(self):
        return 0


def main():
    def boot(name):
        with open(os.path.join(boot_dir, name), "rb") as f:
            return f.read()

    cmdline = os.environ.get("UNKERNEL_CMDLINE") or boot("unkernel.cmdline").decode()
    script = os.environ.get("UNKERNEL_INPUT")
    script = script.replace("\\n", "\n") if script else None
    disks = []
    for spec in filter(None, os.environ.get("UNKERNEL_DISKS", "").split(",")):
        path, _, mode = spec.partition(":")
        read_only = mode == "ro"
        disks.append((os.open(path, os.O_RDONLY if read_only else os.O_RDWR), read_only))
    # `UNKERNEL_NET=1` runs the slirp module.
    # `UNKERNEL_FORWARD=8080:80,...` forwards the host's loopback ports.
    # `UNKERNEL_SHARE=name=dir[:ro],...` serves directories through the kw9p module.
    # The guest mounts one with `kwbox 9p name dir`.
    net = None
    if os.environ.get("UNKERNEL_NET"):
        import net as net_module
        import slirp_gen

        forwards = [tuple(map(int, f.split(":"))) for f in filter(None, os.environ.get("UNKERNEL_FORWARD", "").split(","))]
        net = net_module.SlirpNet(slirp_gen, forwards)
    share = None
    dirs = []
    for spec in filter(None, os.environ.get("UNKERNEL_SHARE", "").split(",")):
        name, _, path = spec.partition("=")
        read_only = path.endswith(":ro")
        dirs.append((name, path[:-3] if read_only else path, read_only))
    if dirs:
        import kw9p_gen
        import net as net_module

        share = net_module.Share(kw9p_gen, dirs)
    terminal = Terminal() if script is None and os.isatty(0) else None
    console = Console(script, terminal)
    pages = memory_mib * 16
    memory = K.unkernelRt.Memory(pages, pages)
    host = Host(["vmlinux", cmdline], {"initrd": boot("unkernel.initrd")}, console, disks, net, share,
                terminal, memory)

    def start():
        host.inst = K.unkernel({"env": {"memory": memory}, "unkernel": host, "wasi_snapshot_preview1": host})
        print("[host] instantiated in %.2f s" % (time.monotonic() - T0), file=sys.stderr)
        host.inst.invoke("_start")
        raise RuntimeError("_start returned")

    host.spawn(start)
    while True:
        try:
            result = host.done.get(timeout=0.5)
            break
        except queue.Empty:
            continue
    if terminal:
        terminal.restore()
    code = 1
    if isinstance(result, K.unkernelRt.Exit):
        code = result.code
        reason = "panic: " + host.stderr.decode(errors="replace").strip() if code == 253 else "halt"
        print("\r\n[host] proc_exit(%d) %s" % (code, reason), file=sys.stderr)
    else:
        print("\r\n[host] died: %r" % (result,), file=sys.stderr)
        import traceback

        traceback.print_exception(result)
    stats = {k: round(v, 2) if isinstance(v, float) else v for k, v in host.stats.items()}
    print("[host] %.2f s, stats %s" % (time.monotonic() - T0, stats), file=sys.stderr)
    sys.stdout.flush()
    os._exit(code)


main()
