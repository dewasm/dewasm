function Rt_F32FromBits(b,  s, e, m, v) {
  s = b >= 2147483648
  if (s) b -= 2147483648
  e = int(b / 8388608)
  m = b % 8388608
  if (e == 255) {
    v = m ? Rt_NAN : Rt_INF
  } else if (e == 0) {
    v = m * 1.401298464324817e-45
  } else {
    v = (m / 8388608 + 1) * 2 ^ (e - 127)
  }
  return s ? -v : v
}
