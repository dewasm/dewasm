# requires: rt/IsNan
function Rt_SatU32(x) {
  if (Rt_IsNan(x) || x <= 0) return 0
  if (x >= 4294967295) return 4294967295
  return int(x)
}
