# Append the bytes of the string S and a NUL to the array B from index N on; the result is the new N.
# A string of printable ASCII maps through `index`; any other goes through `od`.
# Under a UTF-8 locale, gawk and the One True Awk read a string as characters, not bytes.
function Rt_Wasi_Bytes(s, b, n,  i, q, line, f, k, j) {
  if (s ~ /^[ -~]*$/) {
    for (i = 1; i <= length(s); i++)
      b[n++] = index(" !\"#$%&'()*+,-./0123456789:;<=>?@ABCDEFGHIJKLMNOPQRSTUVWXYZ[\\]^_`abcdefghijklmnopqrstuvwxyz{|}~", substr(s, i, 1)) + 31
  } else {
    gsub(/'/, "'\\''", s)
    q = "printf '%s' '" s "' | od -An -v -tu1"
    while ((q | getline line) > 0) {
      k = split(line, f, " ")
      for (j = 1; j <= k; j++) b[n++] = f[j] + 0
    }
    close(q)
  }
  b[n++] = 0
  return n
}
