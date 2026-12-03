;; requires: wasi/string-list-sizes
(defun Rt-wasi-environ_sizes_get (count-ptr size-ptr)
  (Rt-wasi-string-list-sizes Rt-wasi-env count-ptr size-ptr))
