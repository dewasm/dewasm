# requires: rt/StoreI64, rt/F64Bits
def Rt_StoreF64(m: blob, a: number, v: float)
  Rt_StoreI64(m, a, Rt_F64Bits(v))
enddef
