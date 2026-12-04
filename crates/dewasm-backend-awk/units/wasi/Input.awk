# Read all of standard input once, as decimal bytes from `od`, into `Rt_wasi_in`.
# `od` reads the bytes unchanged, NUL and a final newline included, whatever the locale.
function Rt_Wasi_Input(  q, line, f, k, j) {
  if (Rt_wasi_inread) return
  Rt_wasi_inread = 1
  Rt_wasi_inn = 0
  Rt_wasi_inpos = 0
  q = "od -An -v -tu1"
  while ((q | getline line) > 0) {
    k = split(line, f, " ")
    for (j = 1; j <= k; j++) Rt_wasi_in[Rt_wasi_inn++] = f[j] + 0
  }
  close(q)
}
