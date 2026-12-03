# requires: rt/MemCheck
def Rt_StoreI32(m: blob, a: number, v: number)
  Rt_MemCheck(m, a, 4)
  m[a] = and(v, 0xff)
  m[a + 1] = and(v >> 8, 0xff)
  m[a + 2] = and(v >> 16, 0xff)
  m[a + 3] = and(v >> 24, 0xff)
enddef
