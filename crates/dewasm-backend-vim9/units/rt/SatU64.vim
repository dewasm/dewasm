# requires: rt/Float2UWord
def Rt_SatU64(x: float): number
  if isnan(x) || x <= 0.0
    return 0
  endif
  return x >= 18446744073709551616.0 ? -1 : Rt_Float2UWord(x)
enddef
