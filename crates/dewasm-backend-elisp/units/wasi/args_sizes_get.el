;; requires: wasi/string-list-sizes
(defun Rt-wasi-args_sizes_get (count-ptr size-ptr)
  (Rt-wasi-string-list-sizes Rt-wasi-args count-ptr size-ptr))
