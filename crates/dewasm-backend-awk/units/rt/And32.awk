# requires: rt/XInit
# POSIX awk has no bitwise operator, so each byte pair is a lookup in the table `Rt_X`.
function Rt_And32(a, b,  al, bl) {
  if (!Rt_XI) Rt_XInit()
  al = a % 65536
  bl = b % 65536
  a = (a - al) / 65536
  b = (b - bl) / 65536
  return Rt_X[al % 256 * 256 + bl % 256] + Rt_X[int(al / 256) * 256 + int(bl / 256)] * 256 \
    + (Rt_X[a % 256 * 256 + b % 256] + Rt_X[int(a / 256) * 256 + int(b / 256)] * 256) * 65536
}
