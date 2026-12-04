# requires: wasi/Flush
# Write the byte B to the descriptor FD, 1 or 2, or to `Api_output` while `Api_capture` is set.
# Bytes collect in `Rt_wasi_run` and go out together; a NUL goes out alone, as `%c` of 0.
# The One True Awk keeps strings as C strings, so no string can hold a NUL.
# Each byte copies the string it extends, so a run goes out at 512 bytes.
function Rt_Wasi_Put(fd, b) {
  if (Api_capture) {
    Api_output[Api_noutput++] = b
  } else if (b) {
    Rt_wasi_run = Rt_wasi_run Rt_wasi_ch[b]
    if (++Rt_wasi_rn >= 512) Rt_Wasi_Flush(fd)
  } else {
    Rt_Wasi_Flush(fd)
    if (fd == 1) printf "%c", 0
    else printf "%c", 0 > "/dev/stderr"
  }
}
