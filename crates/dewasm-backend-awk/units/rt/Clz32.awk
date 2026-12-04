# A binary search: each step moves the leading one bit up when the high half is zero.
function Rt_Clz32(a,  n) {
  if (a == 0) return 32
  n = 0
  if (a < 65536) { n += 16; a *= 65536 }
  if (a < 16777216) { n += 8; a *= 256 }
  if (a < 268435456) { n += 4; a *= 16 }
  if (a < 1073741824) { n += 2; a *= 4 }
  if (a < 2147483648) n++
  return n
}
