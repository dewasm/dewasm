function Rt_Popcnt32(a,  n) {
  n = 0
  while (a > 0) {
    n += a % 2
    a = int(a / 2)
  }
  return n
}
