# requires: rt/IsNan, rt/Trap, rt/Split64
function Rt_TruncU64(x) {
  Rt_H = 0
  if (Rt_IsNan(x)) return Rt_Trap("invalid conversion to integer")
  if (!(x > -1 && x < 18446744073709551616)) return Rt_Trap("integer overflow")
  return Rt_Split64(int(x))
}
