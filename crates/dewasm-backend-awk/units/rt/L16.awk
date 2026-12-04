# requires: rt/Oob, rt/L8
function Rt_L16(a,  r) {
  if (a + 1 >= Rt_MS) return Rt_Oob()
  r = a % 4
  if (r < 3) return int(Rt_M[(a - r) / 4] / Rt_P[8 * r]) % 65536
  return Rt_L8(a) + Rt_L8(a + 1) * 256
}
