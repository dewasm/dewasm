;; requires: wasi/string-list-get
(defun Rt-wasi-environ_get (ptrs buf)
  (Rt-wasi-string-list-get Rt-wasi-env ptrs buf))
