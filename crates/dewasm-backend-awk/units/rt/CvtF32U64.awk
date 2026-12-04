# requires: rt/F32
# The f32 nearest to the unsigned i64 LO, HI.
# Below 2^53 the double is exact, so the only rounding is to single precision.
# Above it, the f32 rounding point is at bit 30 or higher.
# So the low 12 bits only matter as a sticky bit, folded into bit 11 to keep the double exact.
function Rt_CvtF32U64(lo, hi) {
  if (hi < 2097152) return Rt_F32(hi * 4294967296 + lo)
  return Rt_F32(hi * 4294967296 + (lo - lo % 4096) + (lo % 4096 ? 2048 : 0))
}
