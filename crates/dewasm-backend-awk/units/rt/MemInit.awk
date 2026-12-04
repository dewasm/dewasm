# requires: rt/Oob, rt/S8
# Copy N bytes from offset S of the data segment D, of length DN, to address A.
function Rt_MemInit(d, dn, a, s, n,  i) {
  if (s + n > dn || a + n > Rt_MS) return Rt_Oob()
  for (i = 0; i < n; i++) Rt_S8(a + i, d[s + i])
}
