# requires: rt/Oob
# Store the low byte of the i32 V at A.
function Rt_S8(a, v,  r, k, w) {
  if (a >= Rt_MS) return Rt_Oob()
  r = a % 4
  k = (a - r) / 4
  w = Rt_M[k]
  Rt_M[k] = w + (v % 256 - int(w / Rt_P[8 * r]) % 256) * Rt_P[8 * r]
}
