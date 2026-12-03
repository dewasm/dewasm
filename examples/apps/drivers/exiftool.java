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
        java.util.Map<String, String> preopens = new java.util.HashMap<>();
        preopens.put("/dev/null", "/dev/null");
        preopens.put("/work", a[0]);
        preopens.put("/img", a[1]);
        inst = new Zeroperl(imports, null, null, preopens);
        ((Zeroperl.Rt.Fn) inst.Exports.get("_initialize")).invoke(new Object[]{});
        int rc = call("zeroperl_init");
        if (rc != 0) throw new RuntimeException("zeroperl_init rc=" + rc);

        java.util.List<String> exiftoolArgs = new java.util.ArrayList<>();
        for (String arg : java.util.Arrays.copyOfRange(a, 2, a.length)) {
            exiftoolArgs.add("'" + arg.replace("\\", "\\\\").replace("'", "\\'") + "'");
        }
        String driver =
            "BEGIN { *CORE::GLOBAL::exit = sub (;$) { die \"zeroperl_exit\\n\" }; }\n"
            + "@ARGV = (" + String.join(", ", exiftoolArgs) + ");\n"
            + "$0 = '/work/exiftool';\n"
            + "do '/work/exiftool';\n";
        byte[] u = driver.getBytes(java.nio.charset.StandardCharsets.UTF_8);
        byte[] c = java.util.Arrays.copyOf(u, u.length + 1); // trailing NUL
        int ptr = call("malloc", c.length);
        inst.memory.init(Integer.toUnsignedLong(ptr), c, 0, c.length);
        call("zeroperl_eval", ptr, 0, 0, 0);
        call("zeroperl_flush");
    }
}
