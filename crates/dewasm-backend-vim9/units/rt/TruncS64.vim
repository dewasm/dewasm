# requires: rt/TruncCheck, rt/Float2Word
def Rt_TruncS64(x: float): number
  Rt_TruncCheck(x, -9223372036854777856.0, 9223372036854775808.0)
  return Rt_Float2Word(x)
enddef
