# requires: rt/Oob, rt/S8
# The whole words of the range take V in each byte; the bytes at either end are stored one by one.
function Rt_MemFill(d, v, n,  e, w, k, last) {
  if (d + n > Rt_MS) return Rt_Oob()
  v %= 256
  e = d + n
  while (d < e && d % 4) Rt_S8(d++, v)
  w = v * 16843009
  last = int(e / 4)
  for (k = d / 4; k < last; k++) Rt_M[k] = w
  if (d < last * 4) d = last * 4
  while (d < e) Rt_S8(d++, v)
}
