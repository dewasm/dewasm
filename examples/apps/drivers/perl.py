import sys

inst = Zeroperl(
    {"env": {"call_host_function": lambda a, b, c: 0}},
    preopens={"/dev/null": "/dev/null"},
)
inst.invoke("_initialize")
rc = inst.invoke("zeroperl_init")
assert rc == 0, "zeroperl_init rc=%d" % rc
mem = inst.memory

prog = sys.argv[1].encode("utf-8") + b"\x00"
ptr = inst.invoke("malloc", len(prog))
mem.init(ptr, prog, 0, len(prog))
inst.invoke("zeroperl_eval", ptr, 0, 0, 0)
inst.invoke("zeroperl_flush")
