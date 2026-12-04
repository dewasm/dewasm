# requires: rt/L32, rt/S8, rt/S32, wasi/Input
function Rt_Wasi_fd_read(fd, iovs, cnt, nread,  i, p, n, total, k) {
  if (fd != 0) return 8
  Rt_Wasi_Input()
  total = 0
  for (i = 0; i < cnt; i++) {
    p = Rt_L32(iovs + 8 * i)
    n = Rt_L32(iovs + 8 * i + 4)
    if (n > Rt_wasi_inn - Rt_wasi_inpos) n = Rt_wasi_inn - Rt_wasi_inpos
    for (k = 0; k < n; k++) Rt_S8(p + k, Rt_wasi_in[Rt_wasi_inpos++])
    if (DEWASM_TRAP) return 0
    total += n
  }
  Rt_S32(nread, total)
  return 0
}
