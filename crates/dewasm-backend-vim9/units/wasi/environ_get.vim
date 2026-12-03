# requires: wasi/StringListGet
def Rt_Wasi_environ_get(ptrs: number, buf: number): number
  return Rt_Wasi_StringListGet(Rt_wasi_env, ptrs, buf)
enddef
