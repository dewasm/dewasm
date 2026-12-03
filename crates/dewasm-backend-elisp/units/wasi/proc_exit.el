(defun Rt-wasi-proc_exit (code)
  (signal 'Rt-exit (list code)))
