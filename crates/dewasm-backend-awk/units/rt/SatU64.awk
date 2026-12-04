# requires: rt/IsNan, rt/Split64
function Rt_SatU64(x) {
  Rt_H = 0
  if (Rt_IsNan(x) || x <= 0) return 0
  if (x >= 18446744073709551616) {
    Rt_H = 4294967295
    return 4294967295
  }
  return Rt_Split64(int(x))
}
