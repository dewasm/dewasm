;; requires: rt/load-i64, rt/f64-from-bits
(defun Rt-load-f64 (m a)
  (Rt-f64-from-bits (Rt-load-i64 m a)))
