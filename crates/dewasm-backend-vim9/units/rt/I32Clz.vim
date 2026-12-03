# requires: rt/I64Clz
def Rt_I32Clz(a: number): number
  return Rt_I64Clz(a) - 32
enddef
