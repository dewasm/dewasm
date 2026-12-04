# requires: rt/Mul32
# The low 64 bits of the product of two i64s, each a low word and a high word.
# The product of the low words is built from 16-bit halves, so every partial sum stays exact.
function Rt_Mul64(alo, ahi, blo, bhi,  a0, b0, a1, b1, m, t) {
  a0 = alo % 65536
  b0 = blo % 65536
  a1 = (alo - a0) / 65536
  b1 = (blo - b0) / 65536
  m = a0 * b1 + a1 * b0
  t = a0 * b0 + m % 65536 * 65536
  Rt_H = (a1 * b1 + int(m / 65536) + int(t / 4294967296) \
    + Rt_Mul32(alo, bhi) + Rt_Mul32(ahi, blo)) % 4294967296
  return t % 4294967296
}
