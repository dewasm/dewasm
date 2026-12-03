# requires: rt/StoreI64, wasi/Now
def Rt_Wasi_clock_time_get(id: number, precision: number, ptr: number): number
  if id > 3
    return 28
  endif
  Rt_StoreI64(Rt_wasi_mem, ptr, Rt_Wasi_Now(id))
  return 0
enddef
