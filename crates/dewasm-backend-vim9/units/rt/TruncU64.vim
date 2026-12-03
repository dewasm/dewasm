# requires: rt/TruncCheck, rt/Float2UWord
def Rt_TruncU64(x: float): number
  Rt_TruncCheck(x, -1.0, 18446744073709551616.0)
  return Rt_Float2UWord(x)
enddef
