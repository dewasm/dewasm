# requires: rt/LoadI64, rt/F64FromBits
def Rt_LoadF64(m: blob, a: number): float
  return Rt_F64FromBits(Rt_LoadI64(m, a))
enddef
