# The state of the bundled WASI.
# `Rt_wasi_mem` is the memory of the instance that uses the WASI.
# `Rt_wasi_output` is null, or a function of a file descriptor and a blob that takes the output.
var Rt_wasi_args: list<string> = []
var Rt_wasi_env: list<string> = []
var Rt_wasi_mem: blob = 0z
var Rt_wasi_output: any = null
var Rt_wasi_input: blob = 0z
var Rt_wasi_input_read: bool = false
var Rt_wasi_input_pos: number = 0
var Rt_wasi_epoch: number = 0
var Rt_wasi_epoch_set: bool = false
