# The tables and constants the other units read, built once by `Rt_Init`.
# `Rt_P[k]` is 2^k, and every power in it is exact.
# `Rt_H` takes the high word of a 64-bit result whose low word is the return value.
# Infinity and NaN have no literal, so arithmetic makes them.
function Rt_Init(  k) {
  Rt_P[0] = 1
  for (k = 1; k <= 64; k++) Rt_P[k] = Rt_P[k - 1] * 2
  Rt_INF = 1e308 * 10
  Rt_NAN = Rt_INF - Rt_INF
}
