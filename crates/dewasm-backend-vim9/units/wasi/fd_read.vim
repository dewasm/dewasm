# requires: rt/LoadI32, rt/StoreI32, rt/MemInit, wasi/Input
def Rt_Wasi_fd_read(fd: number, iovs: number, cnt: number, nread: number): number
  if fd != 0
    return 8
  endif
  var input = Rt_Wasi_Input()
  var total = 0
  for i in range(cnt)
    var p = Rt_LoadI32(Rt_wasi_mem, iovs + 8 * i)
    var n = min([Rt_LoadI32(Rt_wasi_mem, iovs + 8 * i + 4), len(input) - Rt_wasi_input_pos])
    Rt_MemInit(Rt_wasi_mem, p, input, Rt_wasi_input_pos, n)
    Rt_wasi_input_pos += n
    total += n
  endfor
  Rt_StoreI32(Rt_wasi_mem, nread, total)
  return 0
enddef
