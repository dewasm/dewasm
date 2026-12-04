# requires: rt/Trap, rt/Split64
# The quotient and remainder of two unsigned i64s.
# The quotient goes to `Rt_QL`/`Rt_QH`, and the remainder to `Rt_RL`/`Rt_RH`.
# Operands below 2^53, or a divisor below 2^21, divide in doubles exactly.
# Otherwise the division runs one bit at a time; the remainder doubled can reach 2^65.
function Rt_DivModU64(alo, ahi, blo, bhi,  a, b, q, r, i, rl, rh, bit) {
  if (blo == 0 && bhi == 0) return Rt_Trap("integer divide by zero")
  if (bhi == 0 && blo < 2097152) {
    Rt_QH = int(ahi / blo)
    r = ahi % blo * 4294967296 + alo
    Rt_QL = int(r / blo)
    Rt_RL = r % blo
    Rt_RH = 0
    return 1
  }
  if (ahi < 2097152 && bhi < 2097152) {
    a = ahi * 4294967296 + alo
    b = bhi * 4294967296 + blo
    q = int(a / b)
    Rt_QL = Rt_Split64(q)
    Rt_QH = Rt_H
    Rt_RL = Rt_Split64(a - q * b)
    Rt_RH = Rt_H
    return 1
  }
  Rt_QL = Rt_QH = rl = rh = 0
  for (i = 63; i >= 0; i--) {
    bit = i >= 32 ? int(ahi / Rt_P[i - 32]) % 2 : int(alo / Rt_P[i]) % 2
    rh = rh * 2 + int(rl / 2147483648)
    rl = rl % 2147483648 * 2 + bit
    if (rh > bhi || rh == bhi && rl >= blo) {
      rh -= bhi + (rl < blo)
      rl = (rl - blo + 4294967296) % 4294967296
      if (i >= 32) Rt_QH += Rt_P[i - 32]
      else Rt_QL += Rt_P[i]
    }
  }
  Rt_RL = rl
  Rt_RH = rh
  return 1
}
