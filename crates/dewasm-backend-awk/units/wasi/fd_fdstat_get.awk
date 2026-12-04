# requires: rt/S32, rt/S64
# Standard input and output are character devices with every right.
function Rt_Wasi_fd_fdstat_get(fd, buf) {
  if (fd > 2) return 8
  Rt_S32(buf, 2)
  Rt_S32(buf + 4, 0)
  Rt_S64(buf + 8, 536870911, 0)
  Rt_S64(buf + 16, 536870911, 0)
  return 0
}
