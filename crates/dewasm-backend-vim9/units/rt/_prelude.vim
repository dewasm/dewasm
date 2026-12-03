# The float constants that have no literal, and the forms of the runtime's exceptions.
# A trap is the exception `wasm trap: MESSAGE`, and `proc_exit` is `wasm exit: CODE`.
const Rt_INF: float = str2float('inf')
const Rt_NINF: float = -str2float('inf')
const Rt_NAN: float = str2float('nan')
