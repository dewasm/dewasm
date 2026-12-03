;; requires: wasi/string-list-get
(defun Rt-wasi-args_get (ptrs buf)
  (Rt-wasi-string-list-get Rt-wasi-args ptrs buf))
