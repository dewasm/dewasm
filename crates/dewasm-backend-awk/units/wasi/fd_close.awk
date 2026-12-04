function Rt_Wasi_fd_close(fd) {
  return fd <= 2 ? 0 : 8
}
