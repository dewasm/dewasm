# requires: wasi/Strings, rt/S32, rt/S8
# Store the NUL-terminated bytes at BUF and their addresses at PTRS.
function Rt_Wasi_StringGet(kind, ptrs, buf,  j, i, n) {
  Rt_Wasi_Strings(kind)
  for (j = 0; j < Rt_wasi_sc[kind]; j++) Rt_S32(ptrs + 4 * j, buf + Rt_wasi_so[kind, j])
  n = Rt_wasi_sn[kind, "n"]
  for (i = 0; i < n; i++) Rt_S8(buf + i, Rt_wasi_sb[kind, i])
  return 0
}
