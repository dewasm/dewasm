# requires: rt/TruncCheck
def Rt_TruncS32(x: float): number
  Rt_TruncCheck(x, -2147483649.0, 2147483648.0)
  return and(float2nr(x), 0xffffffff)
enddef
