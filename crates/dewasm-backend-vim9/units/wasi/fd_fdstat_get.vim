# requires: rt/StoreI32, rt/StoreI64
# Standard input and output are character devices with every right.
def Rt_Wasi_fd_fdstat_get(fd: number, buf: number): number
  if fd > 2
    return 8
  endif
  Rt_StoreI32(Rt_wasi_mem, buf, 2)
  Rt_StoreI32(Rt_wasi_mem, buf + 4, 0)
  Rt_StoreI64(Rt_wasi_mem, buf + 8, 536870911)
  Rt_StoreI64(Rt_wasi_mem, buf + 16, 536870911)
  return 0
enddef
