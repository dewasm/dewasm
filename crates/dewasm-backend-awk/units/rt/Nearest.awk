# Round to the nearest integer, ties to even.
# Below 2^52, adding and taking away 2^52 rounds in the default mode, which ties to even.
# At 2^52 and above every double is an integer already; a zero keeps its sign.
function Rt_Nearest(x,  a) {
  a = x < 0 ? -x : x
  if (!(a < 4503599627370496) || x == 0) return x
  a = a + 4503599627370496 - 4503599627370496
  return x < 0 ? -a : a
}
