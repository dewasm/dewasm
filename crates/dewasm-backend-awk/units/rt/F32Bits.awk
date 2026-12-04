# requires: rt/IsNan, rt/Negative, rt/Exp2
# The f32 bit pattern of a double that holds an f32 value.
# Every NaN is the positive quiet one, as in `Rt_F64Bits`.
function Rt_F32Bits(x,  a, e, b) {
  if (Rt_IsNan(x)) return 2143289344
  b = Rt_Negative(x) ? 2147483648 : 0
  a = x < 0 ? -x : x
  if (a == Rt_INF) return b + 2139095040
  if (a < 1.1754943508222875e-38) return b + a * 7.1362384635298e44
  e = Rt_Exp2(a)
  return b + (e + 127) * 8388608 + (a / 2 ^ e - 1) * 8388608
}
