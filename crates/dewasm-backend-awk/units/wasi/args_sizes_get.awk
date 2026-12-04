# requires: wasi/StringSizes
function Rt_Wasi_args_sizes_get(count_ptr, size_ptr) {
  return Rt_Wasi_StringSizes(0, count_ptr, size_ptr)
}
