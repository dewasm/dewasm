# requires: rt/TruncCheck
def Rt_TruncU32(x: float): number
  Rt_TruncCheck(x, -1.0, 4294967296.0)
  return float2nr(x)
enddef
