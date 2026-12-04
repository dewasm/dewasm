# requires: rt/IsNan, rt/Negative, rt/Exp2
# The bit pattern of a double: the low word is the result, and the high word goes to `Rt_H`.
# No awk reads the payload or the sign of a NaN, so every NaN is the positive quiet one.
# The 52-bit fraction F is an integer, so its two words are exact.
function Rt_F64Bits(x,  a, e, f, w) {
  if (Rt_IsNan(x)) {
    Rt_H = 2146959360
    return 0
  }
  w = Rt_Negative(x) ? 2147483648 : 0
  a = x < 0 ? -x : x
  if (a == Rt_INF) {
    Rt_H = w + 2146435072
    return 0
  }
  if (a < 2.2250738585072014e-308) {
    e = -1023
    f = a * 4.49423283715579e307 * 4503599627370496
  } else {
    e = Rt_Exp2(a)
    f = (a / 2 ^ e - 1) * 4503599627370496
  }
  a = int(f / 4294967296)
  Rt_H = w + (e + 1023) * 1048576 + a
  return f - a * 4294967296
}
