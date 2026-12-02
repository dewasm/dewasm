// Host for the dewasm Java conversion of unkernel.wasm.
// It mirrors the JS host of unkernel 0.3.0 (`dist/_chunks/core.mjs`).
// Each kernel task runs on its own thread, and a SynchronousQueue hands the CPU over:
// exactly one thread runs at a time, in place of JSPI stack switching.
//
// Usage: `java Main BOOT_DIR [MEMORY_MIB]`
// UNKERNEL_INPUT types its lines one per shell prompt; UNKERNEL_DISKS attaches files as disks.

import java.io.RandomAccessFile;
import java.lang.invoke.MethodHandles;
import java.lang.invoke.VarHandle;
import java.nio.ByteOrder;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.concurrent.BlockingQueue;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.SynchronousQueue;
import java.util.concurrent.TimeUnit;

public class Main {
    static final VarHandle U16 = MethodHandles.byteArrayViewVarHandle(short[].class, ByteOrder.LITTLE_ENDIAN);
    static final VarHandle U32 = MethodHandles.byteArrayViewVarHandle(int[].class, ByteOrder.LITTLE_ENDIAN);
    static final VarHandle U64 = MethodHandles.byteArrayViewVarHandle(long[].class, ByteOrder.LITTLE_ENDIAN);
    static final int ENODEV = 19, EAGAIN = 6, EBADF = 8, EINVAL = 28, ENOENT = 44, ENOTDIR = 54, EROFS = 69;
    static final long STACK = 1L << 30;

    record Disk(RandomAccessFile file, boolean readOnly) {}

    static final class Fd {
        final String kind;
        byte[] data;
        int pos;

        Fd(String kind, byte[] data) {
            this.kind = kind;
            this.data = data;
        }
    }

    Unkernel inst;
    Unkernel.Memory memory;
    final List<byte[]> args = new ArrayList<>();
    final Map<String, byte[]> files = new HashMap<>();
    final Map<Integer, Fd> fds = new HashMap<>();
    final List<Disk> disks = new ArrayList<>();
    final StringBuilder stderr = new StringBuilder();
    final long start = System.nanoTime();
    // Console chunks as byte[], and frames for the guest as Frame.
    final BlockingQueue<Object> input = new LinkedBlockingQueue<>();
    record Frame(byte[] data) {}
    record Resize() {}

    // Ctrl-] leaves the session, as in the JavaScript host and telnet.
    static final byte CTRL_CLOSE_BRACKET = 0x1d;
    // Rows in the high half, columns in the low half.
    volatile int consoleSize = (24 << 16) | 80;
    // The terminal's settings before raw mode, or null when standard input is not a terminal.
    String savedStty;

    // Java has no raw mode of its own, so the terminal is set through `stty` on `/dev/tty`.
    // The system's `stty` comes first: GNU `stty` on macOS cannot restore a terminal's speed.
    static final String STTY = Files.isExecutable(Path.of("/bin/stty")) ? "/bin/stty" : "stty";

    static String stty(String... args) {
        List<String> cmd = new ArrayList<>(List.of(STTY));
        cmd.addAll(List.of(args));
        try {
            Process p = new ProcessBuilder(cmd).redirectInput(new java.io.File("/dev/tty"))
                .redirectError(ProcessBuilder.Redirect.INHERIT).start();
            String out = new String(p.getInputStream().readAllBytes()).trim();
            return p.waitFor() == 0 ? out : null;
        } catch (java.io.IOException | InterruptedException e) {
            return null;
        }
    }

    void openTerminal() {
        java.io.Console c = System.console();
        if (c == null || !c.isTerminal()) return;
        savedStty = stty("-g");
        if (savedStty == null || stty("raw", "-echo") == null) return;
        Runtime.getRuntime().addShutdownHook(new Thread(this::restoreTerminal));
        measureTerminal();
        sun.misc.Signal.handle(new sun.misc.Signal("WINCH"), sig -> {
            if (measureTerminal()) input.add(new Resize());
        });
    }

    // Reads the window size and reports whether it changed.
    boolean measureTerminal() {
        String size = stty("size");
        if (size == null) return false;
        String[] rc = size.split("\\s+");
        int rows = Math.min(Integer.parseInt(rc[0]), 0xffff), cols = Math.min(Integer.parseInt(rc[1]), 0xffff);
        if (rows == 0 || cols == 0) return false;
        int next = (rows << 16) | cols, prev = consoleSize;
        consoleSize = next;
        return next != prev;
    }

    synchronized void restoreTerminal() {
        if (savedStty != null) stty(savedStty);
        savedStty = null;
    }
    SlirpNet net;
    Share share;
    final java.util.ArrayDeque<byte[]> netRx = new java.util.ArrayDeque<>();
    boolean inputOpen = true;
    final java.io.ByteArrayOutputStream queued = new java.io.ByteArrayOutputStream();
    byte[] queuedBytes = new byte[0];
    int queuedPos = 0;
    final List<String> script = new ArrayList<>();
    String tail = "";
    boolean typed = false;
    int prompts = 0;
    final Map<Long, SynchronousQueue<Long>> parked = new HashMap<>();
    SynchronousQueue<Long> current;
    final BlockingQueue<Object> done = new LinkedBlockingQueue<>();
    long switches = 0, idles = 0, idleNs = 0;
    int irqAddr = -1;

    byte[] mem() { return memory.d; }
    int u32(long a) { return (int) U32.get(mem(), (int) a); }
    void setU32(long a, int v) { U32.set(mem(), (int) a, v); }
    long u64(long a) { return (long) U64.get(mem(), (int) a); }
    void setU64(long a, long v) { U64.set(mem(), (int) a, v); }

    void raiseIrq(int bits) {
        if (irqAddr < 0) {
            irqAddr = (int) (long) (Long) ((Unkernel.Global) inst.Exports.get("wasm_host_irqs")).value;
        }
        setU32(irqAddr, u32(irqAddr) | bits);
    }

    int queuedLen() { return queuedBytes.length - queuedPos; }

    void enqueue(byte[] chunk) {
        byte[] rest = java.util.Arrays.copyOfRange(queuedBytes, queuedPos, queuedBytes.length);
        byte[] all = new byte[rest.length + chunk.length];
        System.arraycopy(rest, 0, all, 0, rest.length);
        System.arraycopy(chunk, 0, all, rest.length, chunk.length);
        queuedBytes = all;
        queuedPos = 0;
    }

    // Moves arrived console input into the queue, waiting at most `nanos`.
    boolean pump(long nanos) throws InterruptedException {
        if (typed) {
            typed = false;
            raiseIrq(2);
            return true;
        }
        if (!inputOpen && net == null) {
            if (nanos > 0) TimeUnit.NANOSECONDS.sleep(Math.min(nanos, 60_000_000_000L));
            return false;
        }
        Object event = nanos <= 0 ? input.poll() : input.poll(nanos, TimeUnit.NANOSECONDS);
        if (event == null) return false;
        if (event instanceof Resize) {
            raiseIrq(2);
            return true;
        }
        if (event instanceof Frame f) {
            netRx.add(f.data());
            // Take every frame already waiting, so one wake-up delivers a burst.
            while (input.peek() instanceof Frame) netRx.add(((Frame) input.poll()).data());
            raiseIrq(4);
            return true;
        }
        byte[] chunk = (byte[]) event;
        if (chunk.length == 0) {
            inputOpen = false;
            return false;
        }
        enqueue(chunk);
        raiseIrq(2);
        return true;
    }

    void onOutput(byte[] data) {
        if (script.isEmpty()) return;
        tail = tail + new String(data, java.nio.charset.StandardCharsets.UTF_8);
        if (tail.length() > 64) tail = tail.substring(tail.length() - 64);
        String shown = tail.replaceAll("\u001b\\[[0-9;?]*[A-Za-z]", "");
        if (!(shown.endsWith("# ") || shown.endsWith("$ ") || shown.endsWith("⇒ "))) return;
        prompts++;
        if (prompts == 1) System.err.printf("[host] first prompt at %.2f s%n", (System.nanoTime() - start) / 1e9);
        tail = "";
        enqueue(script.remove(0).getBytes(java.nio.charset.StandardCharsets.UTF_8));
        typed = true;
    }

    long monoNs() { return System.nanoTime() - start; }

    long clockNs(int id) {
        if (id == 0) {
            java.time.Instant now = java.time.Instant.now();
            return now.getEpochSecond() * 1_000_000_000L + now.getNano();
        }
        return monoNs();
    }

    static int i(Object o) { return (Integer) o; }
    static long l(Object o) { return (Long) o; }

    Map<String, Object> wasi() {
        Map<String, Object> m = new HashMap<>();
        m.put("args_sizes_get", (Unkernel.Rt.Fn) a -> {
            int total = 0;
            for (byte[] x : args) total += x.length;
            setU32(i(a[0]), args.size());
            setU32(i(a[1]), total);
            return 0;
        });
        m.put("args_get", (Unkernel.Rt.Fn) a -> {
            int argv = i(a[0]), out = i(a[1]);
            for (int k = 0; k < args.size(); k++) {
                byte[] x = args.get(k);
                setU32(argv + 4L * k, out);
                System.arraycopy(x, 0, mem(), out, x.length);
                out += x.length;
            }
            return 0;
        });
        m.put("clock_time_get", (Unkernel.Rt.Fn) a -> {
            int id = i(a[0]);
            if (id > 3) return EINVAL;
            if (id != 0) {
                try { pump(0); } catch (InterruptedException e) { throw new RuntimeException(e); }
            }
            setU64(i(a[2]), clockNs(id));
            return 0;
        });
        m.put("random_get", (Unkernel.Rt.Fn) a -> {
            byte[] r = new byte[i(a[1])];
            new java.security.SecureRandom().nextBytes(r);
            System.arraycopy(r, 0, mem(), i(a[0]), r.length);
            return 0;
        });
        m.put("fd_write", (Unkernel.Rt.Fn) a -> {
            Fd f = fds.get(i(a[0]));
            if (f == null || !(f.kind.equals("stdout") || f.kind.equals("stderr"))) return EBADF;
            int iovs = i(a[1]), n = i(a[2]), total = 0;
            for (int k = 0; k < n; k++) {
                int p = u32(iovs + 8L * k), len = u32(iovs + 8L * k + 4);
                byte[] data = java.util.Arrays.copyOfRange(mem(), p, p + len);
                if (f.kind.equals("stdout")) {
                    System.out.write(data, 0, data.length);
                    System.out.flush();
                    onOutput(data);
                } else {
                    stderr.append(new String(data, java.nio.charset.StandardCharsets.UTF_8));
                    if (stderr.length() > 4096) stderr.delete(0, stderr.length() - 4096);
                }
                total += len;
            }
            setU32(i(a[3]), total);
            return 0;
        });
        m.put("fd_read", (Unkernel.Rt.Fn) a -> {
            Fd f = fds.get(i(a[0]));
            if (f == null) return EBADF;
            int iovs = i(a[1]), n = i(a[2]), total = 0;
            for (int k = 0; k < n; k++) {
                int p = u32(iovs + 8L * k), len = u32(iovs + 8L * k + 4);
                int got;
                if (f.kind.equals("stdin")) {
                    got = Math.min(len, queuedLen());
                    System.arraycopy(queuedBytes, queuedPos, mem(), p, got);
                    queuedPos += got;
                } else if (f.kind.equals("file")) {
                    got = Math.min(len, f.data.length - f.pos);
                    System.arraycopy(f.data, f.pos, mem(), p, got);
                    f.pos += got;
                } else {
                    return EBADF;
                }
                total += got;
                if (got < len) break;
            }
            if (f.kind.equals("stdin") && total == 0 && n > 0) return EAGAIN;
            setU32(i(a[3]), total);
            return 0;
        });
        m.put("fd_close", (Unkernel.Rt.Fn) a -> {
            Fd f = fds.get(i(a[0]));
            if (f == null || !f.kind.equals("file")) return EBADF;
            fds.remove(i(a[0]));
            return 0;
        });
        m.put("fd_filestat_get", (Unkernel.Rt.Fn) a -> {
            Fd f = fds.get(i(a[0]));
            if (f == null) return EBADF;
            int out = i(a[1]);
            java.util.Arrays.fill(mem(), out, out + 64, (byte) 0);
            mem()[out + 16] = (byte) (f.kind.equals("file") ? 4 : f.kind.equals("dir") ? 3 : 2);
            setU64(out + 24, 1);
            if (f.kind.equals("file")) setU64(out + 32, f.data.length);
            return 0;
        });
        m.put("fd_prestat_get", (Unkernel.Rt.Fn) a -> {
            Fd f = fds.get(i(a[0]));
            if (f == null || !f.kind.equals("dir")) return EBADF;
            setU32(i(a[1]), 0);
            setU32(i(a[1]) + 4L, 1);
            return 0;
        });
        m.put("path_open", (Unkernel.Rt.Fn) a -> {
            Fd d = fds.get(i(a[0]));
            if (d == null) return EBADF;
            if (!d.kind.equals("dir")) return ENOTDIR;
            int oflags = i(a[4]);
            if ((oflags & 9) != 0) return EROFS;
            int path = i(a[2]), len = i(a[3]);
            String name = new String(mem(), path, len, java.nio.charset.StandardCharsets.UTF_8).replaceFirst("^(\\.?/)+", "");
            byte[] data = files.get(name);
            if (data == null) return ENOENT;
            if ((oflags & 2) != 0) return ENOTDIR;
            int fd = 4;
            while (fds.containsKey(fd)) fd++;
            fds.put(fd, new Fd("file", data));
            setU32(i(a[8]), fd);
            return 0;
        });
        m.put("poll_oneoff", (Unkernel.Rt.Fn) a -> {
            try { return pollOneoff(i(a[0]), i(a[1]), i(a[2]), i(a[3])); }
            catch (InterruptedException e) { throw new RuntimeException(e); }
        });
        m.put("sched_yield", (Unkernel.Rt.Fn) a -> {
            try { pump(0); } catch (InterruptedException e) { throw new RuntimeException(e); }
            return 0;
        });
        m.put("proc_exit", (Unkernel.Rt.Fn) a -> { throw new Unkernel.Rt.Exit(i(a[0])); });
        return m;
    }

    int pollOneoff(int inp, int out, int nsubs, int nevents) throws InterruptedException {
        if (nsubs == 0) return EINVAL;
        idles++;
        long[][] subs = new long[nsubs][];
        for (int k = 0; k < nsubs; k++) {
            int b = inp + 48 * k;
            long userdata = u64(b);
            int tag = mem()[b + 8];
            if (tag == 0) {
                int clock = u32(b + 16);
                long timeout = u64(b + 24);
                boolean abs = (((short) U16.get(mem(), b + 40)) & 1) != 0;
                subs[k] = new long[] {userdata, tag, clock, abs ? timeout : clockNs(clock) + timeout};
            } else {
                subs[k] = new long[] {userdata, tag, u32(b + 16), 0};
            }
        }
        while (true) {
            if (writeReady(subs, out, nevents)) return 0;
            long wait = 60_000_000_000L;
            for (long[] s : subs) {
                if (s[1] == 0) wait = Math.min(wait, Math.max(0, s[3] - clockNs((int) s[2])));
            }
            long from = System.nanoTime();
            boolean got = pump(wait);
            idleNs += System.nanoTime() - from;
            if (got) {
                writeReady(subs, out, nevents);
                return 0;
            }
        }
    }

    boolean writeReady(long[][] subs, int out, int nevents) {
        int count = 0;
        for (long[] s : subs) {
            int errno = 0;
            long nbytes = 0;
            if (s[1] == 0) {
                if (clockNs((int) s[2]) < s[3]) continue;
            } else {
                Fd f = fds.get((int) s[2]);
                if (f == null || f.kind.equals("dir")) errno = EBADF;
                else if (s[1] == 1) {
                    if (f.kind.equals("stdin")) {
                        if (queuedLen() == 0) continue;
                        nbytes = queuedLen();
                    } else if (f.kind.equals("file")) nbytes = f.data.length - f.pos;
                    else errno = EBADF;
                } else if (s[1] != 2 || f.kind.equals("stdin")) errno = EBADF;
            }
            int b = out + 32 * count;
            java.util.Arrays.fill(mem(), b, b + 32, (byte) 0);
            setU64(b, s[0]);
            U16.set(mem(), b + 8, (short) errno);
            mem()[b + 10] = (byte) s[1];
            setU64(b + 16, nbytes);
            count++;
        }
        setU32(nevents, count);
        return count > 0;
    }

    // The value a resumed task receives is the task it was switched from.
    long switchTo(long prev, long next, int isNew, int prevDead) throws InterruptedException {
        switches++;
        SynchronousQueue<Long> me = current;
        if (prevDead == 0) parked.put(prev, me);
        if (isNew != 0) {
            parked.remove(next);
            SynchronousQueue<Long> ch = new SynchronousQueue<>();
            current = ch;
            spawn("task", () -> {
                ((Unkernel.Rt.Fn) inst.Exports.get("ret_from_fork")).invoke(new Object[] {prev, next});
                throw new IllegalStateException("task returned from ret_from_fork");
            });
        } else {
            SynchronousQueue<Long> target = parked.remove(next);
            if (target == null) throw new IllegalStateException("switch to unknown task 0x" + Long.toHexString(next));
            current = target;
            target.put(prev);
        }
        if (prevDead != 0) {
            Thread.currentThread().join();
        }
        return me.take();
    }

    void spawn(String name, Runnable body) {
        Thread t = new Thread(null, () -> {
            try {
                body.run();
            } catch (Throwable e) {
                done.add(e);
            }
        }, name, STACK);
        t.setDaemon(true);
        t.start();
    }

    Map<String, Object> unkernel() {
        Map<String, Object> m = new HashMap<>();
        m.put("wasm_switch_to", (Unkernel.Rt.Fn) a -> {
            try { return switchTo(l(a[0]), l(a[1]), i(a[2]), i(a[3])); }
            catch (InterruptedException e) { throw new RuntimeException(e); }
        });
        m.put("wasm_snapshot_point", (Unkernel.Rt.Fn) a -> -16);
        m.put("wasm_dump_stacktrace", (Unkernel.Rt.Fn) a -> {
            int out = (int) l(a[0]);
            mem()[out] = 0;
            return null;
        });
        m.put("wasm_driver_console_size", (Unkernel.Rt.Fn) a -> consoleSize);
        m.put("wasm_driver_block_info", (Unkernel.Rt.Fn) a -> {
            int dev = i(a[0]);
            if (dev >= disks.size()) return -ENODEV;
            Disk d = disks.get(dev);
            int info = (int) l(a[1]);
            try { setU64(info, d.file().length()); } catch (java.io.IOException e) { return -5; }
            setU32(info + 8, d.readOnly() ? 1 : 2);
            setU32(info + 12, 512);
            return 0;
        });
        m.put("wasm_driver_block_reap", (Unkernel.Rt.Fn) a -> 0L);
        m.put("wasm_driver_block_submit", (Unkernel.Rt.Fn) a -> blockSubmit((int) l(a[0])));
        m.put("wasm_driver_net_init", (Unkernel.Rt.Fn) a -> {
            if (net == null) return -1L;
            System.arraycopy(SlirpNet.GUEST_MAC, 0, mem(), (int) l(a[0]), 6);
            return 0L;
        });
        m.put("wasm_driver_net_rx_len", (Unkernel.Rt.Fn) a -> {
            if (netRx.isEmpty()) {
                try { pump(0); } catch (InterruptedException e) { throw new RuntimeException(e); }
            }
            return netRx.isEmpty() ? 0L : (long) netRx.peekFirst().length;
        });
        m.put("wasm_driver_net_recv", (Unkernel.Rt.Fn) a -> {
            byte[] f = netRx.pollFirst();
            if (f == null) return 0L;
            int at = (int) l(a[0]);
            if (at != 0) System.arraycopy(f, 0, mem(), at, (int) Math.min(l(a[1]), f.length));
            return (long) f.length;
        });
        m.put("wasm_driver_net_send", (Unkernel.Rt.Fn) a -> {
            if (net == null) return -(long) ENODEV;
            int at = (int) l(a[0]), n = (int) l(a[1]);
            net.send(java.util.Arrays.copyOfRange(mem(), at, at + n));
            return (long) n;
        });
        m.put("kw_host_jit_caps", (Unkernel.Rt.Fn) a -> 0);
        if (share != null) {
            m.put("wasm_driver_vsock_init", (Unkernel.Rt.Fn) a -> {
                share.init(i(a[0]), i(a[1]));
                return 0;
            });
            m.put("wasm_driver_vsock_send", (Unkernel.Rt.Fn) a -> {
                share.send(mem(), (int) l(a[0]), 44, (int) l(a[1]), i(a[2]));
                if (share.pending() > 0) raiseIrq(1 << 6);
                return 0;
            });
            m.put("wasm_driver_vsock_rx_len", (Unkernel.Rt.Fn) a -> share.pending());
            m.put("wasm_driver_vsock_recv", (Unkernel.Rt.Fn) a -> share.recv(mem(), (int) l(a[0]), i(a[1])));
            // Only a snapshot keeps connections, and this host takes none.
            m.put("wasm_driver_vsock_keep", (Unkernel.Rt.Fn) a -> 0);
        }
        return m;
    }

    // Every request completes before submit returns, so no request is ever left pending.
    int blockSubmit(int req) {
        int dev = u32(req), op = u32(req + 4), nseg = u32(req + 24);
        long off = u64(req + 8) * 512;
        if (dev >= disks.size()) return -ENODEV;
        Disk d = disks.get(dev);
        try {
            if (op == 0 || op == 1) {
                if (op == 1 && d.readOnly()) return -30;
                for (int k = 0; k < nseg; k++) {
                    int a = (int) u64(req + 32 + 16L * k), len = (int) u64(req + 40 + 16L * k);
                    d.file().seek(off);
                    if (op == 0) d.file().readFully(mem(), a, len);
                    else d.file().write(mem(), a, len);
                    off += len;
                }
            } else if (op == 2) {
                if (!d.readOnly()) d.file().getFD().sync();
            } else {
                return -95;
            }
        } catch (java.io.IOException e) {
            return -5;
        }
        return 0;
    }

    // Every other driver reports that its device is missing; the signatures come from the module.
    static final Map<String, Object> ABSENT = Map.ofEntries(
        Map.entry("wasm_driver_fb_init", -(long) ENODEV), Map.entry("wasm_driver_fb_mode", (1024 << 16) | 768),
        Map.entry("wasm_driver_virtio_init", 0), Map.entry("wasm_driver_virtio_features", 0L),
        Map.entry("wasm_driver_serial_init", -ENODEV), Map.entry("wasm_driver_shm_init", -ENODEV),
        Map.entry("wasm_driver_usb_init", -ENODEV), Map.entry("wasm_driver_input_init", -(long) ENODEV),
        Map.entry("wasm_driver_camera_init", -(long) ENODEV), Map.entry("wasm_driver_bt_init", -ENODEV),
        Map.entry("wasm_driver_sound_init", -(long) ENODEV), Map.entry("wasm_driver_vsock_init", -ENODEV),
        Map.entry("wasm_driver_net_rx_len", 0L));

    Object absent(String name) {
        Object v = ABSENT.get(name);
        if (v != null) return v;
        // The rest are never reached once their device's `init` reports no device.
        return null;
    }

    public static void main(String[] argv) throws Exception {
        Main h = new Main();
        Path dir = Path.of(argv[0]);
        int mib = argv.length > 1 ? Integer.parseInt(argv[1]) : 128;
        String cmdline = System.getenv().getOrDefault("UNKERNEL_CMDLINE", Files.readString(dir.resolve("unkernel.cmdline")));
        h.args.add("vmlinux\0".getBytes());
        h.args.add((cmdline + "\0").getBytes());
        h.files.put("initrd", Files.readAllBytes(dir.resolve("unkernel.initrd")));
        h.fds.put(0, new Fd("stdin", null));
        h.fds.put(1, new Fd("stdout", null));
        h.fds.put(2, new Fd("stderr", null));
        h.fds.put(3, new Fd("dir", null));
        String disks = System.getenv().getOrDefault("UNKERNEL_DISKS", "");
        for (String spec : disks.split(",")) {
            if (spec.isEmpty()) continue;
            boolean ro = spec.endsWith(":ro");
            String path = ro ? spec.substring(0, spec.length() - 3) : spec;
            h.disks.add(new Disk(new RandomAccessFile(path, ro ? "r" : "rw"), ro));
        }
        String script = System.getenv("UNKERNEL_INPUT");
        if (script != null && !script.isEmpty()) {
            for (String line : script.replace("\\n", "\n").split("(?<=\n)")) h.script.add(line);
            h.inputOpen = false;
        } else {
            h.openTerminal();
            Thread reader = new Thread(() -> {
                byte[] buf = new byte[65536];
                try {
                    int n;
                    while ((n = System.in.read(buf)) > 0) {
                        if (h.savedStty != null) {
                            for (int k = 0; k < n; k++) {
                                if (buf[k] != CTRL_CLOSE_BRACKET) continue;
                                h.restoreTerminal();
                                System.err.print("\r\n[host] Ctrl-] pressed, exiting\n");
                                System.exit(0);
                            }
                        }
                        h.input.add(java.util.Arrays.copyOf(buf, n));
                    }
                } catch (java.io.IOException e) {
                    // End of input either way.
                }
                h.input.add(new byte[0]);
            });
            reader.setDaemon(true);
            reader.start();
        }
        if (!System.getenv().getOrDefault("UNKERNEL_NET", "").isEmpty()) {
            // UNKERNEL_FORWARD=2222:22,8080:80 forwards the host's loopback ports to the guest's.
            List<SlirpNet.Forward> forwards = new ArrayList<>();
            for (String spec : System.getenv().getOrDefault("UNKERNEL_FORWARD", "").split(",")) {
                String[] hg = spec.split(":");
                if (hg.length == 2) forwards.add(new SlirpNet.Forward(Integer.parseInt(hg[0]), Integer.parseInt(hg[1])));
            }
            h.net = new SlirpNet(f -> h.input.add(new Frame(f)), forwards);
        }
        // `UNKERNEL_SHARE=name=dir[:ro],...` serves host directories.
        // The guest mounts one with `kwbox 9p name mountpoint`.
        List<Share.Dir> dirs = new ArrayList<>();
        for (String spec : System.getenv().getOrDefault("UNKERNEL_SHARE", "").split(",")) {
            int eq = spec.indexOf('=');
            if (eq < 0) continue;
            String path = spec.substring(eq + 1);
            boolean ro = path.endsWith(":ro");
            dirs.add(new Share.Dir(spec.substring(0, eq), ro ? path.substring(0, path.length() - 3) : path, ro));
        }
        if (!dirs.isEmpty()) h.share = new Share(dirs);
        int pages = mib * 16;
        h.memory = new Unkernel.Memory(pages, pages);
        Map<String, Object> unk = h.unkernel();
        Unkernel.Rt.ImportProvider unkernelImports = name -> {
            Object v = unk.get(name);
            if (v != null) return v;
            Object absent = h.absent(name);
            if (absent != null) return (Unkernel.Rt.Fn) a -> absent;
            return (Unkernel.Rt.Fn) a -> null;
        };
        long t0 = System.nanoTime();
        h.current = new SynchronousQueue<>();
        h.spawn("start", () -> {
            Map<String, Object> imports = new HashMap<>();
            imports.put("env", Map.of("memory", h.memory));
            imports.put("unkernel", unkernelImports);
            imports.put("wasi_snapshot_preview1", h.wasi());
            h.inst = new Unkernel(imports, null, null, null);
            System.err.printf("[host] instantiated in %.2f s%n", (System.nanoTime() - t0) / 1e9);
            ((Unkernel.Rt.Fn) h.inst.Exports.get("_start")).invoke(new Object[] {});
            throw new IllegalStateException("_start returned");
        });
        Object result = h.done.take();
        h.restoreTerminal();
        int code = 1;
        if (result instanceof Unkernel.Rt.Exit e) {
            code = e.code;
            String reason = code == 253 ? "panic: " + h.stderr : "halt";
            System.err.printf("%n[host] proc_exit(%d) %s%n", code, reason);
        } else {
            System.err.printf("%n[host] died: %s%n", result);
            if (result instanceof Throwable t) t.printStackTrace();
        }
        System.err.printf("[host] %.2f s, switches %d, idles %d, idle %.2f s%n",
            (System.nanoTime() - t0) / 1e9, h.switches, h.idles, h.idleNs / 1e9);
        System.exit(code);
    }
}
