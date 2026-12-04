# requires: rt/IsNan
function Rt_SatS32(x) {
  if (Rt_IsNan(x)) return 0
  if (x <= -2147483648) return 2147483648
  if (x >= 2147483647) return 2147483647
  x = int(x)
  return x < 0 ? x + 4294967296 : x
}
