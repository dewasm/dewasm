# The two's complement negation of the i64 LO, HI.
function Rt_Neg64(lo, hi) {
  Rt_H = (4294967295 - hi + (lo == 0)) % 4294967296
  return (4294967296 - lo) % 4294967296
}
