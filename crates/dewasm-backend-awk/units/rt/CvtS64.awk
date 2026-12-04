function Rt_CvtS64(lo, hi) {
  if (hi >= 2147483648) hi -= 4294967296
  return hi * 4294967296 + lo
}
