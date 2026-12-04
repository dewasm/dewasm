# requires: rt/Oob, rt/L32u
# The i64 at A: the low word is the result, and the high word goes to `Rt_H`.
function Rt_L64(a) {
  if (a + 7 >= Rt_MS) {
    Rt_H = 0
    return Rt_Oob()
  }
  Rt_H = Rt_L32u(a + 4)
  return Rt_L32u(a)
}
