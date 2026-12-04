# requires: rt/Ctz32
function Rt_Ctz64(lo, hi) {
  return lo ? Rt_Ctz32(lo) : 32 + Rt_Ctz32(hi)
}
