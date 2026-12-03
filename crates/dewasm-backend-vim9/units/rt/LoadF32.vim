# requires: rt/LoadI32, rt/F32FromBits
def Rt_LoadF32(m: blob, a: number): float
  return Rt_F32FromBits(Rt_LoadI32(m, a))
enddef
