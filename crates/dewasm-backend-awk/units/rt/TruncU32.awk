# requires: rt/IsNan, rt/Trap
function Rt_TruncU32(x) {
  if (Rt_IsNan(x)) return Rt_Trap("invalid conversion to integer")
  if (!(x > -1 && x < 4294967296)) return Rt_Trap("integer overflow")
  return int(x) + 0
}
