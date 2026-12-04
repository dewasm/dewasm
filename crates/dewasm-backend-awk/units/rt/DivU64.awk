# requires: rt/DivModU64
function Rt_DivU64(alo, ahi, blo, bhi) {
  if (!Rt_DivModU64(alo, ahi, blo, bhi)) return Rt_H = 0
  Rt_H = Rt_QH
  return Rt_QL
}
