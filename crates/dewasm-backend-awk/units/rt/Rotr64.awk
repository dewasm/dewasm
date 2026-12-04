# requires: rt/Rotl64
function Rt_Rotr64(lo, hi, k) {
  return Rt_Rotl64(lo, hi, 64 - k % 64)
}
