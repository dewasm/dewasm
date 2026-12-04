# Store the i32 V at A, which the caller has checked against the memory size.
function Rt_S32u(a, v,  r, k, p, w) {
  r = a % 4
  k = (a - r) / 4
  if (r == 0) {
    Rt_M[k] = v
    return
  }
  p = Rt_P[8 * r]
  Rt_M[k] = Rt_M[k] % p + v % Rt_P[32 - 8 * r] * p
  w = Rt_M[k + 1]
  Rt_M[k + 1] = w - w % p + int(v / Rt_P[32 - 8 * r])
}
