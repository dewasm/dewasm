# requires: rt/LoadI32, rt/StoreI32, rt/Trap, wasi/Write
def Rt_Wasi_fd_write(fd: number, iovs: number, cnt: number, nwritten: number): number
  if fd != 1 && fd != 2
    return 8
  endif
  var data = 0z
  for i in range(cnt)
    var p = Rt_LoadI32(Rt_wasi_mem, iovs + 8 * i)
    var n = Rt_LoadI32(Rt_wasi_mem, iovs + 8 * i + 4)
    if p + n > len(Rt_wasi_mem)
      Rt_Trap('out of bounds memory access')
    endif
    if n > 0
      data += Rt_wasi_mem[p : p + n - 1]
    endif
  endfor
  Rt_Wasi_Write(fd, data)
  Rt_StoreI32(Rt_wasi_mem, nwritten, len(data))
  return 0
enddef
