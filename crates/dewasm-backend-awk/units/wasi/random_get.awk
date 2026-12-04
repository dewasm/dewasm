# requires: rt/S8
# `rand` is seeded from the time on first use; the bytes are not cryptographic.
function Rt_Wasi_random_get(buf, n,  i) {
  if (!Rt_wasi_seeded) {
    srand()
    Rt_wasi_seeded = 1
  }
  for (i = 0; i < n; i++) Rt_S8(buf + i, int(rand() * 256))
  return 0
}
