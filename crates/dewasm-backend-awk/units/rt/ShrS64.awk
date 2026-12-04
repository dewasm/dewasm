# requires: rt/ShrU64
# The unsigned shift, with the K high bits set when the sign bit is.
function Rt_ShrS64(lo, hi, k) {
  k %= 64
  if (hi < 2147483648) return Rt_ShrU64(lo, hi, k)
  lo = Rt_ShrU64(lo, hi, k)
  if (k >= 32) {
    Rt_H = 4294967295
    return lo + 4294967296 - Rt_P[64 - k]
  }
  Rt_H += 4294967296 - Rt_P[32 - k]
  return lo
}
