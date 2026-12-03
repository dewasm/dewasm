# Round to the nearest integer, ties to even; `round` itself takes ties away from zero.
# At 2^52 and above every double is an integer already.
# `round(0.0)` is -0.0, so a zero is returned as it is.
def Rt_Nearest(x: float): float
  if isnan(x) || x == 0.0 || abs(x) >= 4503599627370496.0
    return x
  endif
  var r = round(x)
  return abs(r - x) == 0.5 ? 2.0 * round(x / 2.0) : r
enddef
