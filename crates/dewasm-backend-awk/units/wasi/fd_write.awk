# requires: rt/L32, rt/L8, rt/S32, rt/Oob, wasi/Put, wasi/Flush
function Rt_Wasi_fd_write(fd, iovs, cnt, nwritten,  i, p, n, total, e) {
  if (fd != 1 && fd != 2) return 8
  total = 0
  for (i = 0; i < cnt; i++) {
    p = Rt_L32(iovs + 8 * i)
    n = Rt_L32(iovs + 8 * i + 4)
    if (DEWASM_TRAP) return 0
    if (p + n > Rt_MS) return Rt_Oob()
    for (e = p + n; p < e; p++) Rt_Wasi_Put(fd, Rt_L8(p))
    total += n
  }
  Rt_Wasi_Flush(fd)
  Rt_S32(nwritten, total)
  return 0
}
