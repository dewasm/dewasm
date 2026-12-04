# requires: rt/IsNan, rt/Negative
# Wasm orders -0 below +0, and a NaN operand gives a NaN.
function Rt_Fmin(a, b) {
  if (Rt_IsNan(a) || Rt_IsNan(b)) return Rt_NAN
  if (a < b) return a
  if (b < a) return b
  return Rt_Negative(a) ? a : b
}
