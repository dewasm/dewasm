# requires: wasi/StringSizes
function Rt_Wasi_environ_sizes_get(count_ptr, size_ptr) {
  return Rt_Wasi_StringSizes(1, count_ptr, size_ptr)
}
