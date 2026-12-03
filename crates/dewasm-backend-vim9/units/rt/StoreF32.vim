# requires: rt/StoreI32, rt/F32Bits
def Rt_StoreF32(m: blob, a: number, v: float)
  Rt_StoreI32(m, a, Rt_F32Bits(v))
enddef
