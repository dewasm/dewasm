# requires: rt/IsNan, rt/Trap
function Rt_TruncS32(x) {
  if (Rt_IsNan(x)) return Rt_Trap("invalid conversion to integer")
  if (!(x > -2147483649 && x < 2147483648)) return Rt_Trap("integer overflow")
  x = int(x)
  return x < 0 ? x + 4294967296 : x
}
