# requires: rt/And32
# A | B is A + B less the bits they share.
function Rt_Or32(a, b) {
  return a + b - Rt_And32(a, b)
}
