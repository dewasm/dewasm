# requires: rt/Oob
# Memory is the array `Rt_M` of 32-bit words, little-endian: byte A is in word `int(A / 4)`.
# A word never written reads as 0.
function Rt_L8(a,  r) {
  if (a >= Rt_MS) return Rt_Oob()
  r = a % 4
  return int(Rt_M[(a - r) / 4] / Rt_P[8 * r]) % 256
}
