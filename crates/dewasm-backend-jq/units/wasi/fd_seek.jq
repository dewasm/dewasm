# Standard input and output are not seekable.
def wasi_fd_seek: setpath([1]; if .[1][1] <= 2 then 70 else 8 end);
