# requires: rt/DivModU64, rt/Neg64, rt/Trap
# Divide the magnitudes, then negate when the signs differ.
function Rt_DivS64(alo, ahi, blo, bhi,  na, nb) {
  if (alo == 0 && ahi == 2147483648 && blo == 4294967295 && bhi == 4294967295)
    return Rt_Trap("integer overflow") + (Rt_H = 0)
  na = ahi >= 2147483648
  nb = bhi >= 2147483648
  if (na) { alo = Rt_Neg64(alo, ahi); ahi = Rt_H }
  if (nb) { blo = Rt_Neg64(blo, bhi); bhi = Rt_H }
  if (!Rt_DivModU64(alo, ahi, blo, bhi)) return Rt_H = 0
  if (na != nb) return Rt_Neg64(Rt_QL, Rt_QH)
  Rt_H = Rt_QH
  return Rt_QL
}
