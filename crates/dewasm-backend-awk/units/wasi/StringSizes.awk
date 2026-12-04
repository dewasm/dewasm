# requires: wasi/Strings, rt/S32
function Rt_Wasi_StringSizes(kind, count_ptr, size_ptr) {
  Rt_Wasi_Strings(kind)
  Rt_S32(count_ptr, Rt_wasi_sc[kind])
  Rt_S32(size_ptr, Rt_wasi_sn[kind, "n"])
  return 0
}
