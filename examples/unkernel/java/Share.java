import java.util.ArrayList;
import java.util.HashMap;
import java.util.List;
import java.util.Map;

/**
 * Runs the kw9p module, converted from wasm by dewasm, as the guest's vsock peer.
 * The module serves host directories over 9p; dewasm's WASI runtime does its file access.
 * Every call answers at once, so the guest's own thread calls the module directly.
 */
final class Share {
    /** A host directory the guest mounts with `kwbox 9p NAME MOUNTPOINT`. */
    record Dir(String name, String path, boolean readOnly) {}

    final Kw9p p;
    final Kw9p.Memory mem;
    final Kw9p.Rt.Fn init, input, pending, output;
    final int buf;

    Share(List<Dir> dirs) {
        Map<String, String> preopens = new HashMap<>();
        List<String> readOnly = new ArrayList<>();
        for (Dir d : dirs) {
            preopens.put("/" + d.name(), d.path());
            if (d.readOnly()) readOnly.add(d.name());
        }
        String[] env = {"KW9P_READONLY=" + String.join(",", readOnly)};
        p = new Kw9p(Map.of(), new String[] {"kw9p"}, env, preopens);
        if (p.Exports.get("_initialize") instanceof Kw9p.Rt.Fn f) f.invoke(new Object[0]);
        mem = (Kw9p.Memory) p.Exports.get("memory");
        init = fn("kw9p_init");
        input = fn("kw9p_input");
        pending = fn("kw9p_pending");
        output = fn("kw9p_output");
        buf = (Integer) fn("kw9p_buf").invoke(new Object[0]);
    }

    Kw9p.Rt.Fn fn(String name) { return (Kw9p.Rt.Fn) p.Exports.get(name); }

    /** Takes the guest's address and the largest packet it receives, header included. */
    void init(int guestCid, int rxMax) { init.invoke(new Object[] {guestCid, rxMax}); }

    /** Takes a packet from the guest: the header and the payload, both in {@code from}. */
    void send(byte[] from, int header, int headerLen, int payload, int payloadLen) {
        System.arraycopy(from, header, mem.d, buf, headerLen);
        System.arraycopy(from, payload, mem.d, buf + headerLen, payloadLen);
        input.invoke(new Object[] {headerLen + payloadLen});
    }

    /** The length of the next packet for the guest, or 0. */
    int pending() { return (Integer) pending.invoke(new Object[0]); }

    /**
     * Copies the next packet for the guest to `to`, at most `max` bytes.
     * Returns its length.
     */
    int recv(byte[] to, int at, int max) {
        int n = (Integer) output.invoke(new Object[0]);
        if (n < 0) return 0;
        if (at != 0) System.arraycopy(mem.d, buf, to, at, Math.min(max, n));
        return n;
    }
}
