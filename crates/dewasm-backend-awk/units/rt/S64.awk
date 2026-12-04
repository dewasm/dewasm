# requires: rt/Oob, rt/S32u
function Rt_S64(a, lo, hi) {
  if (a + 7 >= Rt_MS) return Rt_Oob()
  Rt_S32u(a, lo)
  Rt_S32u(a + 4, hi)
}
