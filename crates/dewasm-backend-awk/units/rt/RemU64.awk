# requires: rt/DivModU64
function Rt_RemU64(alo, ahi, blo, bhi) {
  if (!Rt_DivModU64(alo, ahi, blo, bhi)) return Rt_H = 0
  Rt_H = Rt_RH
  return Rt_RL
}
