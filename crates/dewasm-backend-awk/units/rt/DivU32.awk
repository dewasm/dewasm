# requires: rt/Trap
# A quotient below 2^53 rounds to an integer only when it is one, so `int` truncates exactly.
function Rt_DivU32(a, b) {
  if (b == 0) return Rt_Trap("integer divide by zero")
  return int(a / b)
}
