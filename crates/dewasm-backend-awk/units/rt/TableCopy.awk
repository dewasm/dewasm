# requires: rt/Trap
# The direction of the loop keeps an overlapping copy within one table correct.
function Rt_TableCopy(dt, dtn, st, stn, d, s, n,  k) {
  if (s + n > stn || d + n > dtn) return Rt_Trap("out of bounds table access")
  if (d <= s) {
    for (k = 0; k < n; k++) dt[d + k] = st[s + k] + 0
  } else {
    for (k = n - 1; k >= 0; k--) dt[d + k] = st[s + k] + 0
  }
}
