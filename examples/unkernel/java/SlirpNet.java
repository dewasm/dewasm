import java.io.IOException;
import java.io.UncheckedIOException;
import java.net.InetAddress;
import java.net.InetSocketAddress;
import java.net.StandardSocketOptions;
import java.nio.ByteBuffer;
import java.nio.channels.DatagramChannel;
import java.nio.channels.ReadableByteChannel;
import java.nio.channels.SelectableChannel;
import java.nio.channels.SelectionKey;
import java.nio.channels.Selector;
import java.nio.channels.ServerSocketChannel;
import java.nio.channels.SocketChannel;
import java.nio.channels.WritableByteChannel;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.Arrays;
import java.util.HashMap;
import java.util.Map;
import java.util.Random;
import java.util.concurrent.ConcurrentLinkedQueue;
import java.util.function.Consumer;

/**
 * Runs the slirp module, converted from wasm by dewasm, as the guest's network.
 * The module holds the TCP/IP stack; this class only gives it non-blocking NIO channels.
 * One thread owns the module and calls it for guest frames, channel readiness, and its timer.
 */
final class SlirpNet {
    static final byte[] GUEST_MAC = {0x52, 0x54, 0x00, 0x12, 0x34, 0x56};

    static final class Sock {
        final SelectableChannel ch;
        final boolean udp;
        SelectionKey key;
        // 0 while connecting, 1 connected, -1 failed.
        int status;

        Sock(SelectableChannel ch, boolean udp, int status) {
            this.ch = ch;
            this.udp = udp;
            this.status = status;
        }
    }

    final Selector selector = Selector.open();
    final ConcurrentLinkedQueue<byte[]> in = new ConcurrentLinkedQueue<>();
    final Map<Integer, Sock> socks = new HashMap<>();
    final Consumer<byte[]> deliver;
    final long start = System.nanoTime();
    final Slirp p;
    final Slirp.Memory mem;
    final Slirp.Rt.Fn input, poll, output;
    final int buf;
    int nextId;

    // The kinds of socket that `sock_open` takes.
    static final int KIND_UDP = 1, KIND_ICMP = 2;

    /** Makes the host's loopback port {@code host} reach the guest's TCP port {@code guest}. */
    record Forward(int host, int guest) {}

    /** Frames for the guest go to {@code deliver}, on the network's own thread. */
    SlirpNet(Consumer<byte[]> deliver, java.util.List<Forward> forwards) throws IOException {
        this.deliver = deliver;
        p = new Slirp(Map.of("slirp_host", imports()), null, null, null);
        mem = (Slirp.Memory) p.Exports.get("memory");
        input = fn("slirp_input");
        poll = fn("slirp_poll");
        output = fn("slirp_output");
        buf = (Integer) fn("slirp_buf").invoke(new Object[0]);
        fn("slirp_init").invoke(new Object[] {hostResolver(), new Random().nextLong(), 0L});
        for (Forward f : forwards) {
            if ((Integer) fn("slirp_forward").invoke(new Object[] {f.host(), f.guest()}) < 0) {
                throw new IOException("slirp: cannot listen on 127.0.0.1:" + f.host());
            }
        }
        Thread t = new Thread(this::run, "slirp");
        t.setDaemon(true);
        t.start();
    }

    Slirp.Rt.Fn fn(String name) { return (Slirp.Rt.Fn) p.Exports.get(name); }

    /** Takes a frame the guest sent; any thread may call it. */
    void send(byte[] frame) {
        in.add(frame);
        selector.wakeup();
    }

    void run() {
        long delay = -1;
        try {
            while (true) {
                if (delay == 0) selector.selectNow();
                else selector.select(delay < 0 ? 0 : delay);
                for (SelectionKey k : selector.selectedKeys()) {
                    if (!k.isValid()) continue;
                    Sock s = (Sock) k.attachment();
                    if (k.isConnectable()) {
                        try {
                            ((SocketChannel) s.ch).finishConnect();
                            s.status = 1;
                            k.interestOps(SelectionKey.OP_READ);
                        } catch (IOException e) {
                            s.status = -1;
                            k.interestOps(0);
                        }
                        continue;
                    }
                    // Readiness is level-triggered: it stays off until the channel is drained.
                    int ops = k.interestOps();
                    if (k.isReadable()) ops &= ~SelectionKey.OP_READ;
                    if (k.isAcceptable()) ops &= ~SelectionKey.OP_ACCEPT;
                    if (k.isWritable()) ops &= ~SelectionKey.OP_WRITE;
                    k.interestOps(ops);
                }
                selector.selectedKeys().clear();
                for (byte[] f; (f = in.poll()) != null; ) {
                    System.arraycopy(f, 0, mem.d, buf, f.length);
                    input.invoke(new Object[] {f.length});
                }
                delay = (Long) poll.invoke(new Object[] {(System.nanoTime() - start) / 1_000_000});
                for (int n; (n = (Integer) output.invoke(new Object[0])) >= 0; ) {
                    deliver.accept(Arrays.copyOfRange(mem.d, buf, buf + n));
                }
            }
        } catch (IOException e) {
            throw new UncheckedIOException(e);
        }
    }

    static int i(Object o) { return (Integer) o; }

    void arm(Sock s, int op) {
        if (s.key.isValid()) s.key.interestOps(s.key.interestOps() | op);
    }

    Map<String, Object> imports() {
        Map<String, Object> m = new HashMap<>();
        // Java has no ICMP socket, so a ping from the guest gets no reply.
        m.put("sock_open", (Slirp.Rt.Fn) a -> i(a[0]) == KIND_ICMP ? -1 : open(i(a[0]) == KIND_UDP, i(a[1]), i(a[2])));
        m.put("sock_listen", (Slirp.Rt.Fn) a -> {
            try {
                ServerSocketChannel c = ServerSocketChannel.open();
                c.configureBlocking(false);
                c.bind(new InetSocketAddress(InetAddress.getLoopbackAddress(), i(a[0])));
                Sock s = new Sock(c, false, 1);
                s.key = c.register(selector, SelectionKey.OP_ACCEPT, s);
                socks.put(++nextId, s);
                return nextId;
            } catch (IOException e) {
                return -1;
            }
        });
        m.put("sock_accept", (Slirp.Rt.Fn) a -> {
            Sock l = socks.get(i(a[0]));
            try {
                SocketChannel c = ((ServerSocketChannel) l.ch).accept();
                if (c == null) {
                    arm(l, SelectionKey.OP_ACCEPT);
                    return -1;
                }
                c.configureBlocking(false);
                c.setOption(StandardSocketOptions.TCP_NODELAY, true);
                Sock s = new Sock(c, false, 1);
                s.key = c.register(selector, SelectionKey.OP_READ, s);
                socks.put(++nextId, s);
                return nextId;
            } catch (IOException e) {
                arm(l, SelectionKey.OP_ACCEPT);
                return -1;
            }
        });
        m.put("sock_status", (Slirp.Rt.Fn) a -> socks.get(i(a[0])).status);
        m.put("sock_send", (Slirp.Rt.Fn) a -> {
            Sock s = socks.get(i(a[0]));
            int len = i(a[2]);
            try {
                int n = ((WritableByteChannel) s.ch).write(ByteBuffer.wrap(mem.d, i(a[1]), len));
                if (s.udp) return len;
                if (n < len) arm(s, SelectionKey.OP_WRITE);
                return n;
            } catch (IOException e) {
                return -1;
            }
        });
        m.put("sock_recv", (Slirp.Rt.Fn) a -> {
            Sock s = socks.get(i(a[0]));
            try {
                int n = ((ReadableByteChannel) s.ch).read(ByteBuffer.wrap(mem.d, i(a[1]), i(a[2])));
                if (n == 0) arm(s, SelectionKey.OP_READ);
                return n;
            } catch (IOException e) {
                return -2;
            }
        });
        m.put("sock_shutdown", (Slirp.Rt.Fn) a -> {
            try {
                ((SocketChannel) socks.get(i(a[0])).ch).shutdownOutput();
            } catch (IOException e) {
                // The connection is gone; the next read reports it.
            }
            return null;
        });
        m.put("sock_close", (Slirp.Rt.Fn) a -> {
            Sock s = socks.remove(i(a[0]));
            s.key.cancel();
            try {
                s.ch.close();
            } catch (IOException e) {
                // Closing anyway.
            }
            return null;
        });
        return m;
    }

    int open(boolean udp, int ip, int port) {
        byte[] b = {(byte) (ip >>> 24), (byte) (ip >>> 16), (byte) (ip >>> 8), (byte) ip};
        try {
            InetSocketAddress addr = new InetSocketAddress(InetAddress.getByAddress(b), port);
            Sock s;
            if (udp) {
                DatagramChannel c = DatagramChannel.open();
                c.configureBlocking(false);
                c.connect(addr);
                s = new Sock(c, true, 1);
                s.key = c.register(selector, SelectionKey.OP_READ, s);
            } else {
                SocketChannel c = SocketChannel.open();
                c.configureBlocking(false);
                c.setOption(StandardSocketOptions.TCP_NODELAY, true);
                boolean done = c.connect(addr);
                s = new Sock(c, false, done ? 1 : 0);
                s.key = c.register(selector, done ? SelectionKey.OP_READ : SelectionKey.OP_CONNECT, s);
            }
            socks.put(++nextId, s);
            return nextId;
        } catch (IOException e) {
            return -1;
        }
    }

    /** The first IPv4 name server of the host, or a public one. */
    static int hostResolver() {
        try {
            for (String line : Files.readAllLines(Path.of("/etc/resolv.conf"))) {
                String[] f = line.trim().split("\\s+");
                if (f.length >= 2 && f[0].equals("nameserver") && f[1].matches("\\d+\\.\\d+\\.\\d+\\.\\d+")) {
                    byte[] a = InetAddress.getByName(f[1]).getAddress();
                    return ((a[0] & 0xff) << 24) | ((a[1] & 0xff) << 16) | ((a[2] & 0xff) << 8) | (a[3] & 0xff);
                }
            }
        } catch (IOException e) {
            // Fall back below.
        }
        return 0x01010101;
    }
}
