def Rt_Wasi_fd_close(fd: number): number
  return fd <= 2 ? 0 : 8
enddef
