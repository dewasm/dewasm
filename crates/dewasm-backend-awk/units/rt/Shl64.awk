# Each word is reduced before it moves, so no intermediate passes 2^32.
function Rt_Shl64(lo, hi, k) {
  k %= 64
  if (k >= 32) {
    Rt_H = lo % Rt_P[64 - k] * Rt_P[k - 32]
    return 0
  }
  Rt_H = hi % Rt_P[32 - k] * Rt_P[k] + int(lo / Rt_P[32 - k])
  return lo % Rt_P[32 - k] * Rt_P[k]
}
