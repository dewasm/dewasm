# requires: rt/Trunc
# The result of a value in (-1, 0) is -0, which `Rt_Trunc` gives.
function Rt_Ceil(x,  t) {
  if (!(x > -4503599627370496 && x < 4503599627370496) || x == 0) return x
  t = Rt_Trunc(x)
  return t < x ? t + 1 : t
}
