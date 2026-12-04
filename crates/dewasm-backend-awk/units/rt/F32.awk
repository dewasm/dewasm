# requires: rt/IsNan, rt/Nearest
# Round a double to single precision, to nearest, ties to even.
# In [2^-126, 2^127) the two subtractions around x * (2^29 + 1) are Veltkamp splitting.
# They round the significand to 24 bits exactly, since a double carries 53 >= 2 * 24 + 2 bits.
# Below 2^-126 the rounding happens at the fixed subnormal exponent 2^-149.
# At or above 2^127 the step is 2^104, and a result that reaches 2^128 is infinity.
function Rt_F32(x,  a, p) {
  a = x < 0 ? -x : x
  if (a >= 1.1754943508222875e-38 && a < 1.7014118346046923e38) {
    p = x * 536870913
    return p - (p - x)
  }
  if (x == 0 || Rt_IsNan(x)) return x
  if (a < 1) return Rt_Nearest(x * 7.1362384635298e44) * 1.401298464324817e-45
  p = Rt_Nearest(x / 20282409603651670423947251286016) * 20282409603651670423947251286016
  if (p >= 340282366920938463463374607431768211456) return Rt_INF
  if (p <= -340282366920938463463374607431768211456) return -Rt_INF
  return p
}
