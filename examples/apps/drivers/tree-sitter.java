public class Main {
    static final java.nio.charset.Charset UTF_8 = java.nio.charset.StandardCharsets.UTF_8;
    static Treesitter inst;

    static int malloc(int n) {
        return (int)(Integer)((Treesitter.Rt.Fn) inst.Exports.get("malloc")).invoke(new Object[]{n});
    }

    static int call(String name, Object... args) {
        return (int)(Integer)((Treesitter.Rt.Fn) inst.Exports.get(name)).invoke(args);
    }

    static int cstr(String s) {
        byte[] u = s.getBytes(UTF_8);
        byte[] c = java.util.Arrays.copyOf(u, u.length + 1); // trailing NUL
        int p = malloc(c.length);
        inst.memory.init(Integer.toUnsignedLong(p), c, 0, c.length);
        return p;
    }

    static String readCstr(int ptr) {
        if (ptr == 0) return null;
        byte[] d = inst.memory.d;
        int end = ptr;
        while (d[end] != 0) end++;
        return new String(inst.memory.read_string(Integer.toUnsignedLong(ptr), end - ptr), UTF_8);
    }

    public static void main(String[] a) throws Exception {
        inst = new Treesitter(null, null, null, null);
        ((Treesitter.Rt.Fn) inst.Exports.get("_initialize")).invoke(new Object[]{});

        String src = a[0];
        int r = call("parse_source", cstr(src), src.getBytes(UTF_8).length);
        if (r == 0) throw new RuntimeException("parse failed");
        System.out.println(readCstr(r));
        ((Treesitter.Rt.Fn) inst.Exports.get("free")).invoke(new Object[]{r});
    }
}
