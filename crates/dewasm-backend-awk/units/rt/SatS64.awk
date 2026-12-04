# requires: rt/IsNan, rt/Split64
function Rt_SatS64(x) {
  Rt_H = 0
  if (Rt_IsNan(x)) return 0
  if (x < -9223372036854775808) x = -9223372036854775808
  if (x >= 9223372036854775808) {
    Rt_H = 2147483647
    return 4294967295
  }
  return Rt_Split64(int(x))
}
