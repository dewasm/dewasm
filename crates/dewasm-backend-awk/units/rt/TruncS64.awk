# requires: rt/IsNan, rt/Trap, rt/Split64
function Rt_TruncS64(x) {
  Rt_H = 0
  if (Rt_IsNan(x)) return Rt_Trap("invalid conversion to integer")
  if (!(x >= -9223372036854775808 && x < 9223372036854775808)) return Rt_Trap("integer overflow")
  return Rt_Split64(int(x))
}
