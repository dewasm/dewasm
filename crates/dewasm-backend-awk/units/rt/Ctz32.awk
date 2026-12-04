function Rt_Ctz32(a,  n) {
  if (a == 0) return 32
  n = 0
  if (a % 65536 == 0) { n += 16; a /= 65536 }
  if (a % 256 == 0) { n += 8; a /= 256 }
  if (a % 16 == 0) { n += 4; a /= 16 }
  if (a % 4 == 0) { n += 2; a /= 4 }
  if (a % 2 == 0) n++
  return n
}
