# The time in nanoseconds since the epoch, to whole seconds: POSIX awk has no clock of its own.
# `date +%s` is not in POSIX, but the `date` of GNU and of the BSDs both print it.
function Rt_Wasi_Now(  q, t) {
  q = "date +%s"
  t = 0
  q | getline t
  close(q)
  return t * 1000000000
}
