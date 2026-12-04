# requires: rt/Trap
function Rt_DivS32(a, b) {
  if (b == 0) return Rt_Trap("integer divide by zero")
  if (a == 2147483648 && b == 4294967295) return Rt_Trap("integer overflow")
  if (a >= 2147483648) a -= 4294967296
  if (b >= 2147483648) b -= 4294967296
  a = int(a / b)
  return a < 0 ? a + 4294967296 : a
}
