# requires: rt/Oob, rt/L32u
function Rt_L32(a) {
  if (a + 3 >= Rt_MS) return Rt_Oob()
  return Rt_L32u(a)
}
