;; requires: rt/load-16
(defun Rt-load-i64-16s (m a)
  (let ((v (Rt-load-16 m a)))
    (if (< v 32768) v (+ v 18446744073709486080))))
