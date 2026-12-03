inst = Libpcap.new
inst.invoke("_initialize")
mem = inst.memory

def cstr(inst, mem, s)
  p = inst.invoke("malloc", s.bytesize + 1)
  mem.init(p, "#{s}\0", 0, s.bytesize + 1)
  p
end

prog = inst.invoke("compile_filter", cstr(inst, mem, ARGV.fetch(0)), 1, 65535)
raise "compile failed" if prog.zero?
n = mem.iwl(prog)
n.times do |i|
  base = prog + 4 + i * 8
  code = mem.uwlh(base)
  jt = mem.uwlb(base + 2)
  jf = mem.uwlb(base + 3)
  k = mem.iwl(base + 4)
  puts "#{code} #{jt} #{jf} #{k}"
end
inst.invoke("free", prog)
