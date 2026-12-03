# requires: wasi/StringListGet
def Rt_Wasi_args_get(ptrs: number, buf: number): number
  return Rt_Wasi_StringListGet(Rt_wasi_args, ptrs, buf)
enddef
