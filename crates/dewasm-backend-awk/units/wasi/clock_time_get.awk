# requires: wasi/Now, rt/S64, rt/Split64
# Every clock reads the real time, so the monotonic clock never goes back only while it does not.
function Rt_Wasi_clock_time_get(id, precision_lo, precision_hi, ptr,  lo) {
  if (id > 3) return 28
  lo = Rt_Split64(Rt_Wasi_Now())
  Rt_S64(ptr, lo, Rt_H)
  return 0
}
