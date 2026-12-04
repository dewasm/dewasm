# requires: rt/Trunc
# A zero keeps its sign, so it is returned before `Rt_Trunc` reads it.
function Rt_Floor(x,  t) {
  if (!(x > -4503599627370496 && x < 4503599627370496) || x == 0) return x
  t = Rt_Trunc(x)
  return t > x ? t - 1 : t
}
