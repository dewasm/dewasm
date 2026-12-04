# requires: wasi/Bytes
# The bytes of the arguments (KIND 0) or the environment (KIND 1), read once.
# `Rt_wasi_sb[kind, i]` is the byte I; `Rt_wasi_so[kind, j]` is where string J starts.
function Rt_Wasi_Strings(kind,  n, j, c) {
  if ((kind, "n") in Rt_wasi_sn) return
  c = kind ? Api_envc : Api_argc
  n = 0
  for (j = 0; j < c; j++) {
    Rt_wasi_so[kind, j] = n
    delete Rt_wasi_tmp
    Rt_wasi_tn = Rt_Wasi_Bytes(kind ? Api_envv[j] : Api_argv[j], Rt_wasi_tmp, 0)
    for (Rt_wasi_ti = 0; Rt_wasi_ti < Rt_wasi_tn; Rt_wasi_ti++)
      Rt_wasi_sb[kind, n++] = Rt_wasi_tmp[Rt_wasi_ti]
  }
  Rt_wasi_sn[kind, "n"] = n
  Rt_wasi_sc[kind] = c
}
