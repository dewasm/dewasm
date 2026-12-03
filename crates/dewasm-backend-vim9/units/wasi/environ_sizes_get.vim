# requires: wasi/StringListSizes
def Rt_Wasi_environ_sizes_get(count_ptr: number, size_ptr: number): number
  return Rt_Wasi_StringListSizes(Rt_wasi_env, count_ptr, size_ptr)
enddef
