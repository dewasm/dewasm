# requires: rt/Exp2, rt/Nearest
# Round a double to single precision, to nearest, ties to even.
# In [2^-126, 2^127) the two subtractions around x * (2^29 + 1) are Veltkamp splitting.
# They round the significand to 24 bits exactly, since a double carries 53 >= 2 * 24 + 2 bits.
# Below 2^-126 the rounding happens at the fixed subnormal exponent 2^-149.
# At or above 2^127 the rounded result can reach 2^128, which is not an f32 but infinity.
def Rt_F32(x: float): float
  var a = abs(x)
  if a >= 1.1754943508222875e-38 && a < 1.7014118346046923e38
    var p = x * 536870913.0
    return p - (p - x)
  endif
  if a == 0.0 || a == Rt_INF || isnan(x)
    return x
  endif
  if a < 1.0
    return Rt_Nearest(x * pow(2.0, 149)) * pow(2.0, -149)
  endif
  var e = Rt_Exp2(a)
  var r = Rt_Nearest(x * pow(2.0, 23 - e)) * pow(2.0, e - 23)
  if abs(r) >= pow(2.0, 128)
    return x < 0.0 ? Rt_NINF : Rt_INF
  endif
  return r
enddef
