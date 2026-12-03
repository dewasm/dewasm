# requires: wasi/StringListSizes
def Rt_Wasi_args_sizes_get(count_ptr: number, size_ptr: number): number
  return Rt_Wasi_StringListSizes(Rt_wasi_args, count_ptr, size_ptr)
enddef
