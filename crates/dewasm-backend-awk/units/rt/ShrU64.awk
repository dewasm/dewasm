function Rt_ShrU64(lo, hi, k) {
  k %= 64
  if (k >= 32) {
    Rt_H = 0
    return int(hi / Rt_P[k - 32])
  }
  Rt_H = int(hi / Rt_P[k])
  return int(lo / Rt_P[k]) + hi % Rt_P[k] * Rt_P[32 - k]
}
