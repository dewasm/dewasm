# requires: rt/Oob, rt/S8
function Rt_S16(a, v,  r, k, w) {
  if (a + 1 >= Rt_MS) return Rt_Oob()
  r = a % 4
  if (r == 3) {
    Rt_S8(a, v)
    Rt_S8(a + 1, int(v / 256))
    return
  }
  k = (a - r) / 4
  w = Rt_M[k]
  Rt_M[k] = w + (v % 65536 - int(w / Rt_P[8 * r]) % 65536) * Rt_P[8 * r]
}
