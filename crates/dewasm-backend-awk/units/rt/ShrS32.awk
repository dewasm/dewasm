# A >> K with the sign bit copied into the K high bits; K is reduced already.
function Rt_ShrS32(a, k) {
  if (a < 2147483648) return int(a / Rt_P[k])
  return int(a / Rt_P[k]) + 4294967296 - Rt_P[32 - k]
}
