# requires: rt/MemInit
def Rt_Wasi_random_get(buf: number, n: number): number
  var bytes = 0z
  for i in range(n)
    bytes->add(and(rand(), 0xff))
  endfor
  Rt_MemInit(Rt_wasi_mem, buf, bytes, 0, n)
  return 0
enddef
