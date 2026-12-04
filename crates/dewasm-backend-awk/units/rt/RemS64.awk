# requires: rt/DivModU64, rt/Neg64
# The remainder takes the sign of the dividend.
function Rt_RemS64(alo, ahi, blo, bhi,  na) {
  na = ahi >= 2147483648
  if (na) { alo = Rt_Neg64(alo, ahi); ahi = Rt_H }
  if (bhi >= 2147483648) { blo = Rt_Neg64(blo, bhi); bhi = Rt_H }
  if (!Rt_DivModU64(alo, ahi, blo, bhi)) return Rt_H = 0
  if (na) return Rt_Neg64(Rt_RL, Rt_RH)
  Rt_H = Rt_RH
  return Rt_RL
}
