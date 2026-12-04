# requires: rt/Trap
function Rt_RemU32(a, b) {
  if (b == 0) return Rt_Trap("integer divide by zero")
  return a % b
}
