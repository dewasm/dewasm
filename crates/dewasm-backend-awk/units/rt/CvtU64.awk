# The double nearest to the unsigned i64 LO, HI: one rounding, in the addition.
function Rt_CvtU64(lo, hi) {
  return hi * 4294967296 + lo
}
