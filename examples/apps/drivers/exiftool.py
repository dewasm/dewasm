import sys

inst = Zeroperl(
    {"env": {"call_host_function": lambda a, b, c: 0}},
    preopens={
        "/dev/null": "/dev/null",
        "/work": sys.argv[1],
        "/img": sys.argv[2],
    },
)
inst.invoke("_initialize")
rc = inst.invoke("zeroperl_init")
assert rc == 0, "zeroperl_init rc=%d" % rc
mem = inst.memory

exiftool_args = ", ".join(
    "'" + a.replace("\\", "\\\\").replace("'", "\\'") + "'" for a in sys.argv[3:]
)
driver = (
    'BEGIN { *CORE::GLOBAL::exit = sub (;$) { die "zeroperl_exit\\n" }; }\n'
    + "@ARGV = (" + exiftool_args + ");\n"
    + "$0 = '/work/exiftool';\n"
    + "do '/work/exiftool';\n"
).encode("utf-8") + b"\x00"
ptr = inst.invoke("malloc", len(driver))
mem.init(ptr, driver, 0, len(driver))
inst.invoke("zeroperl_eval", ptr, 0, 0, 0)
inst.invoke("zeroperl_flush")
