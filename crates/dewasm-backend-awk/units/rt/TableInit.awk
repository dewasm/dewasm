# requires: rt/Trap
# Copy N entries from S of the element segment E, of length EN, to D of the table T of size TN.
# Also used for the active element segments while instantiating.
function Rt_TableInit(t, tn, e, en, d, s, n,  k) {
  if (s + n > en || d + n > tn) return Rt_Trap("out of bounds table access")
  for (k = 0; k < n; k++) t[d + k] = e[s + k] + 0
}
