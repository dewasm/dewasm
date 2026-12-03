(defun Rt-wasi-fd_close (fd)
  (if (memq fd '(0 1 2)) 0 8))
