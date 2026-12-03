# requires: rt/Negative
# Wasm orders -0 below +0, and a NaN operand gives a NaN.
def Rt_Fmin(a: float, b: float): float
  if isnan(a) || isnan(b)
    return Rt_NAN
  endif
  if a != b
    return a < b ? a : b
  endif
  return Rt_Negative(a) ? a : b
enddef
