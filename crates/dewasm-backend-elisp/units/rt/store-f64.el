;; requires: rt/store-i64, rt/f64-bits
(defun Rt-store-f64 (m a v)
  (Rt-store-i64 m a (Rt-f64-bits v)))
