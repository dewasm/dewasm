# requires: rt/Abs, rt/Negative
function Rt_Copysign(a, b) {
  a = Rt_Abs(a)
  return Rt_Negative(b) ? -a : a
}
