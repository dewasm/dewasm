# Start a trap with MESSAGE: each function returns at its next check of `DEWASM_TRAP`.
# The value 1 is a trap, 2 a `proc_exit`, and 3 a link error; the first one stays.
function Rt_Trap(message) {
  if (!DEWASM_TRAP) {
    DEWASM_TRAP = 1
    DEWASM_MSG = message
  }
  return 0
}
