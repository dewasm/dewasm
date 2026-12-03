# Write the blob DATA to the file descriptor FD, 1 or 2.
# Appending keeps a standard output redirected to a file from being truncated on each write.
def Rt_Wasi_Write(fd: number, data: blob)
  if type(Rt_wasi_output) == v:t_func
    call(Rt_wasi_output, [fd, data])
  elseif len(data) > 0
    writefile(data, fd == 1 ? '/dev/stdout' : '/dev/stderr', 'ab')
  endif
enddef
