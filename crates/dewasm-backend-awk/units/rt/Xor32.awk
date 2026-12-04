# requires: rt/And32
function Rt_Xor32(a, b) {
  return a + b - 2 * Rt_And32(a, b)
}
