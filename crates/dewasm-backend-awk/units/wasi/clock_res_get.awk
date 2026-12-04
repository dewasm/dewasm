# requires: rt/S64
# The clocks count whole seconds.
function Rt_Wasi_clock_res_get(id, ptr) {
  if (id > 3) return 28
  Rt_S64(ptr, 1000000000, 0)
  return 0
}
