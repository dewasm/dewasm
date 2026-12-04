# requires: rt/IsNan, rt/Negative
function Rt_Fmax(a, b) {
  if (Rt_IsNan(a) || Rt_IsNan(b)) return Rt_NAN
  if (a > b) return a
  if (b > a) return b
  return Rt_Negative(a) ? b : a
}
