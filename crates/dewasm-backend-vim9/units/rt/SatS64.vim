# requires: rt/Float2Word
def Rt_SatS64(x: float): number
  if isnan(x)
    return 0
  endif
  if x <= -9223372036854775808.0
    return v:numbermin
  endif
  return x >= 9223372036854775808.0 ? v:numbermax : Rt_Float2Word(x)
enddef
