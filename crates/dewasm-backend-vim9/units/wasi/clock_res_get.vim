# requires: rt/StoreI64
def Rt_Wasi_clock_res_get(id: number, ptr: number): number
  if id > 3
    return 28
  endif
  Rt_StoreI64(Rt_wasi_mem, ptr, 1000)
  return 0
enddef
