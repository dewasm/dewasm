# requires: rt/IsNan, rt/Negative
# A division by zero ends an awk program, so a zero divisor gives the IEEE result here.
# The test `b == 0 && b != 1` is false for a NaN in every awk.
function Rt_Fdiv(a, b) {
  if (b == 0 && b != 1) {
    if (a == 0 && a != 1 || Rt_IsNan(a)) return Rt_NAN
    return Rt_Negative(a) == Rt_Negative(b) ? Rt_INF : -Rt_INF
  }
  return a / b
}
