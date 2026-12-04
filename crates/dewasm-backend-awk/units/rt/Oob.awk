# requires: rt/Trap
function Rt_Oob() {
  return Rt_Trap("out of bounds memory access")
}
