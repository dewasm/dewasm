inst = Treesitter.new
inst.invoke("_initialize")
mem = inst.memory

def cstr(inst, mem, s)
  p = inst.invoke("malloc", s.bytesize + 1)
  mem.init(p, "#{s}\0", 0, s.bytesize + 1)
  p
end

src = ARGV.fetch(0)
r = inst.invoke("parse_source", cstr(inst, mem, src), src.bytesize)
raise "parse failed" if r.zero?
fin = r
fin += 1 while mem.uwlb(fin) != 0
puts mem.read_string(r, fin - r)
inst.invoke("free", r)
