# requires: wasi/StringGet
function Rt_Wasi_args_get(ptrs, buf) {
  return Rt_Wasi_StringGet(0, ptrs, buf)
}
