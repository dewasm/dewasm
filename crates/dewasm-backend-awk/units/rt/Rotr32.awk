function Rt_Rotr32(a, k) {
  k = 32 - k % 32
  return a * Rt_P[k] % 4294967296 + int(a / Rt_P[32 - k])
}
