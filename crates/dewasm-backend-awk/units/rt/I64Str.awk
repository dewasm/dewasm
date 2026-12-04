# The unsigned decimal of the i64 LO, HI, for the host.
# Each step divides by 10^6; a remainder times 2^32 stays below 2^53.
function Rt_I64Str(lo, hi,  s, r, t) {
  if (hi < 2097152) return sprintf("%.0f", hi * 4294967296 + lo)
  s = ""
  while (hi > 0 || lo >= 1000000) {
    r = hi % 1000000
    hi = int(hi / 1000000)
    t = r * 4294967296 + lo
    lo = int(t / 1000000)
    s = sprintf("%06d", t % 1000000) s
  }
  return sprintf("%d", lo) s
}
