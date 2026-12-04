# requires: rt/Negative
function Rt_Abs(x) {
  return Rt_Negative(x) ? -x : x
}
