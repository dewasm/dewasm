# The i32 at A, which the caller has checked against the memory size.
# An address that is not a multiple of 4 takes the high bytes of one word and the low of the next.
function Rt_L32u(a,  r, k) {
  r = a % 4
  k = (a - r) / 4
  if (r == 0) return Rt_M[k] + 0
  return int(Rt_M[k] / Rt_P[8 * r]) + Rt_M[k + 1] % Rt_P[8 * r] * Rt_P[32 - 8 * r]
}
