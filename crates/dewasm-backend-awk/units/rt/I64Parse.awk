# requires: rt/Neg64
# The i64 of the decimal S from the host, with an optional sign; the high word goes to `Rt_H`.
function Rt_I64Parse(s,  n, i, lo, hi, t) {
  s = s ""
  n = substr(s, 1, 1) == "-"
  if (n || substr(s, 1, 1) == "+") s = substr(s, 2)
  lo = hi = 0
  for (i = 1; i <= length(s); i++) {
    t = lo * 10 + index("0123456789", substr(s, i, 1)) - 1
    lo = t % 4294967296
    hi = (hi * 10 + int(t / 4294967296)) % 4294967296
  }
  if (n) return Rt_Neg64(lo, hi)
  Rt_H = hi
  return lo
}
