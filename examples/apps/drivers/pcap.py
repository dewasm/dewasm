import sys

inst = Libpcap({})
inst.invoke("_initialize")
mem = inst.memory


def cstr(s):
    b = s.encode("utf-8") + b"\x00"
    p = inst.invoke("malloc", len(b))
    mem.init(p, b, 0, len(b))
    return p


prog = inst.invoke("compile_filter", cstr(sys.argv[1]), 1, 65535)
assert prog != 0, "compile failed"
n = mem.iwl(prog)
for i in range(n):
    base = prog + 4 + i * 8
    code = mem.uwlh(base)
    jt = mem.uwlb(base + 2)
    jf = mem.uwlb(base + 3)
    k = mem.iwl(base + 4)
    print("%d %d %d %d" % (code, jt, jf, k))
inst.invoke("free", prog)
