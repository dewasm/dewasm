;; requires: rt/store-i64
;; Emacs has no monotonic clock, so every clock reads the real time in nanoseconds.
(defun Rt-wasi-clock_time_get (id _precision ptr)
  (if (> id 3)
      28
    (Rt-store-i64 (symbol-value Rt-wasi-memory) ptr (car (time-convert nil 1000000000)))
    0))
