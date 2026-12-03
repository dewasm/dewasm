public class Main {
    static Zeroperl inst;

    static int call(String name, Object... args) {
        return (int)(Integer)((Zeroperl.Rt.Fn) inst.Exports.get(name)).invoke(args);
    }

    public static void main(String[] a) throws Exception {
        java.util.Map<String, Object> env = new java.util.HashMap<>();
        env.put("call_host_function", (Zeroperl.Rt.Fn) args -> 0);
        java.util.Map<String, java.util.Map<String, Object>> imports = new java.util.HashMap<>();
        imports.put("env", env);
        inst = new Zeroperl(imports, null, null, java.util.Map.of("/dev/null", "/dev/null"));
        ((Zeroperl.Rt.Fn) inst.Exports.get("_initialize")).invoke(new Object[]{});
        int rc = call("zeroperl_init");
        if (rc != 0) throw new RuntimeException("zeroperl_init rc=" + rc);

        byte[] u = a[0].getBytes(java.nio.charset.StandardCharsets.UTF_8);
        byte[] c = java.util.Arrays.copyOf(u, u.length + 1); // trailing NUL
        int ptr = call("malloc", c.length);
        inst.memory.init(Integer.toUnsignedLong(ptr), c, 0, c.length);
        call("zeroperl_eval", ptr, 0, 0, 0);
        call("zeroperl_flush");
    }
}
