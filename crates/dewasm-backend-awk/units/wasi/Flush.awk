function Rt_Wasi_Flush(fd) {
  if (Rt_wasi_rn == 0) return
  if (fd == 1) printf "%s", Rt_wasi_run
  else printf "%s", Rt_wasi_run > "/dev/stderr"
  Rt_wasi_run = ""
  Rt_wasi_rn = 0
}
