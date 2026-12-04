# Standard input and output are not seekable.
function Rt_Wasi_fd_seek(fd, offset_lo, offset_hi, whence, newoffset) {
  return fd <= 2 ? 70 : 8
}
