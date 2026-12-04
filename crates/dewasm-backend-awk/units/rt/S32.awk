# requires: rt/Oob, rt/S32u
function Rt_S32(a, v) {
  if (a + 3 >= Rt_MS) return Rt_Oob()
  Rt_S32u(a, v)
}
