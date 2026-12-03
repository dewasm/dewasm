# requires: rt/I64Ctz
def Rt_I32Ctz(a: number): number
  return a == 0 ? 32 : Rt_I64Ctz(a)
enddef
