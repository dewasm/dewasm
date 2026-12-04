# requires: rt/CvtF32U64
function Rt_CvtF32S64(lo, hi) {
  if (hi < 2147483648) return Rt_CvtF32U64(lo, hi)
  return -Rt_CvtF32U64((4294967296 - lo) % 4294967296, (4294967295 - hi + (lo == 0)) % 4294967296)
}
