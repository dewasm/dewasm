import sys

inst = Treesitter({})
inst.invoke("_initialize")
mem = inst.memory


def cstr(s):
    b = s.encode("utf-8") + b"\x00"
    p = inst.invoke("malloc", len(b))
    mem.init(p, b, 0, len(b))
    return p


src = sys.argv[1]
b = src.encode("utf-8")
r = inst.invoke("parse_source", cstr(src), len(b))
assert r != 0, "parse failed"
end = mem.data.index(0, r)
print(mem.read_string(r, end - r).decode("utf-8"))
inst.invoke("free", r)
