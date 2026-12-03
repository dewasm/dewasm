# requires: rt/LoadI32
def Rt_LoadI64(m: blob, a: number): number
  return Rt_LoadI32(m, a) + (Rt_LoadI32(m, a + 4) << 32)
enddef
