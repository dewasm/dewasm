# Kind 2 of `DEWASM_TRAP`: the guest stops as a trap does, with its code in `DEWASM_EXIT`.
function Rt_Wasi_proc_exit(code) {
  if (!DEWASM_TRAP) {
    DEWASM_TRAP = 2
    DEWASM_MSG = "exit"
    DEWASM_EXIT = code
  }
}
