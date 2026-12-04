# requires: wasi/StringGet
function Rt_Wasi_environ_get(ptrs, buf) {
  return Rt_Wasi_StringGet(1, ptrs, buf)
}
