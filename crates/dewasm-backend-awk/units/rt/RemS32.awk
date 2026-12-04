# requires: rt/Trap
# The remainder of `%` takes the sign of the dividend, as wasm's does.
function Rt_RemS32(a, b) {
  if (b == 0) return Rt_Trap("integer divide by zero")
  if (a >= 2147483648) a -= 4294967296
  if (b >= 2147483648) b -= 4294967296
  a %= b
  return a < 0 ? a + 4294967296 : a
}
