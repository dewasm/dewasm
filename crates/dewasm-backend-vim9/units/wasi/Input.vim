# The whole of standard input, read once on first use.
# `readblob` reads only the bytes a pipe holds at that moment, so a late writer would be lost.
# `readfile` in binary mode reads to the end of the input.
# `str2blob` joins its lines with the newline bytes it split at, so every byte comes back.
def Rt_Wasi_Input(): blob
  if !Rt_wasi_input_read
    Rt_wasi_input_read = true
    try
      Rt_wasi_input = str2blob(readfile('/dev/stdin', 'b'))
    catch
      Rt_wasi_input = 0z
    endtry
  endif
  return Rt_wasi_input
enddef
