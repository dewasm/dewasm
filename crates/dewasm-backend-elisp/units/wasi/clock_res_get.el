;; requires: rt/store-i64
(defun Rt-wasi-clock_res_get (id ptr)
  (if (> id 3)
      28
    (Rt-store-i64 (symbol-value Rt-wasi-memory) ptr 1000)
    0))
