# requires: rt/Clz32
function Rt_Clz64(lo, hi) {
  return hi ? Rt_Clz32(hi) : 32 + Rt_Clz32(lo)
}
