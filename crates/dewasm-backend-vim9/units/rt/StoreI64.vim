# requires: rt/MemCheck
def Rt_StoreI64(m: blob, a: number, v: number)
  Rt_MemCheck(m, a, 8)
  for k in range(8)
    m[a + k] = and(v >> (8 * k), 0xff)
  endfor
enddef
