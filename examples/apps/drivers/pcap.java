public class Main {
    static final java.nio.charset.Charset UTF_8 = java.nio.charset.StandardCharsets.UTF_8;
    static Libpcap inst;

    static int malloc(int n) {
        return (int)(Integer)((Libpcap.Rt.Fn) inst.Exports.get("malloc")).invoke(new Object[]{n});
    }

    static int call(String name, Object... args) {
        return (int)(Integer)((Libpcap.Rt.Fn) inst.Exports.get(name)).invoke(args);
    }

    static int cstr(String s) {
        byte[] u = s.getBytes(UTF_8);
        byte[] c = java.util.Arrays.copyOf(u, u.length + 1); // trailing NUL
        int p = malloc(c.length);
        inst.memory.init(Integer.toUnsignedLong(p), c, 0, c.length);
        return p;
    }

    public static void main(String[] a) throws Exception {
        inst = new Libpcap(null, null, null, null);
        ((Libpcap.Rt.Fn) inst.Exports.get("_initialize")).invoke(new Object[]{});

        int prog = call("compile_filter", cstr(a[0]), 1, 65535);
        if (prog == 0) throw new RuntimeException("compile failed");
        byte[] d = inst.memory.d;
        int n = inst.memory.i32_load(Integer.toUnsignedLong(prog));
        for (int i = 0; i < n; i++) {
            int base = prog + 4 + i * 8;
            int code = (d[base] & 0xff) | ((d[base + 1] & 0xff) << 8);
            int jt = d[base + 2] & 0xff;
            int jf = d[base + 3] & 0xff;
            int k = inst.memory.i32_load(Integer.toUnsignedLong(base + 4));
            System.out.println(code + " " + jt + " " + jf + " " + k);
        }
        ((Libpcap.Rt.Fn) inst.Exports.get("free")).invoke(new Object[]{prog});
    }
}
