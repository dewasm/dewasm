# The whole of standard input, read once on first use.
def Rt_Wasi_Input(): blob
  if !Rt_wasi_input_read
    Rt_wasi_input_read = true
    try
      Rt_wasi_input = readblob('/dev/stdin')
    catch
      Rt_wasi_input = 0z
    endtry
  endif
  return Rt_wasi_input
enddef
