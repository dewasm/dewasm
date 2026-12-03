# Standard input and output are not seekable.
def Rt_Wasi_fd_seek(fd: number, offset: number, whence: number, newoffset: number): number
  return fd <= 2 ? 70 : 8
enddef
