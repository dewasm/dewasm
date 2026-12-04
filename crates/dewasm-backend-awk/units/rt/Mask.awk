# The i32 congruent to the integer X, for an X that may be negative.
function Rt_Mask(x) {
  x %= 4294967296
  return x < 0 ? x + 4294967296 : x
}
