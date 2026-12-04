# Whether the sign of X is negative; `atan2` tells -0 from +0, and a NaN counts as positive.
function Rt_Negative(x) {
  return x < 0 || x == 0 && x != 1 && atan2(x, -1) < 0
}
