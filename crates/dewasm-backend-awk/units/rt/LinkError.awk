# A failed instantiation: kind 3 of `DEWASM_TRAP`.
function Rt_LinkError(message) {
  if (!DEWASM_TRAP) {
    DEWASM_TRAP = 3
    DEWASM_MSG = message
  }
  return 0
}
