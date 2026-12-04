# requires: rt/Trap
# A call past the depth limit; the interpreter's own stack would end the process instead.
function Rt_Exhaust() {
  return Rt_Trap("call stack exhausted")
}
