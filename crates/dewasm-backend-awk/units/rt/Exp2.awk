# The exponent e of a positive finite A: 2^e <= A < 2^(e + 1), for A of at least 2^-1022.
# `log` gives an estimate, and the comparisons with exact powers of two correct it.
function Rt_Exp2(a,  e) {
  e = int(log(a) / 0.6931471805599453)
  if (e > 1023) e = 1023
  if (e < -1022) e = -1022
  while (e > -1022 && 2 ^ e > a) e--
  while (e < 1023 && 2 ^ (e + 1) <= a) e++
  return e
}
