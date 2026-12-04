function Rt_Rotl64(lo, hi, k,  t) {
  k %= 64
  if (k >= 32) {
    t = lo
    lo = hi
    hi = t
    k -= 32
  }
  Rt_H = hi % Rt_P[32 - k] * Rt_P[k] + int(lo / Rt_P[32 - k])
  return lo % Rt_P[32 - k] * Rt_P[k] + int(hi / Rt_P[32 - k])
}
