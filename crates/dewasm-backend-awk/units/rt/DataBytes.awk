# Append the bytes of TEXT to the array D from index DN on; TEXT holds decimals split by commas.
# The result is the new length.
function Rt_DataBytes(d, dn, text,  b, n, i) {
  n = split(text, b, ",")
  for (i = 1; i <= n; i++) d[dn + i - 1] = b[i] + 0
  return dn + n
}
