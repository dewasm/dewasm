# The double of the bit pattern LO, HI; a NaN loses its payload and its sign.
# Each product is exact: an integer below 2^53 times a power of two in range.
function Rt_F64FromBits(lo, hi,  s, e, m, v) {
  s = hi >= 2147483648
  if (s) hi -= 2147483648
  e = int(hi / 1048576)
  m = hi % 1048576 * 4294967296 + lo
  if (e == 2047) {
    v = m ? Rt_NAN : Rt_INF
  } else if (e == 0) {
    v = m / 4503599627370496 * 2.2250738585072014e-308
  } else {
    v = (m / 4503599627370496 + 1) * 2 ^ (e - 1023)
  }
  return s ? -v : v
}
