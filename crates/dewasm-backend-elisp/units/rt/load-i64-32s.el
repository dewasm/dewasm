;; requires: rt/load-i32
(defun Rt-load-i64-32s (m a)
  (let ((v (Rt-load-i32 m a)))
    (if (< v 2147483648) v (+ v 18446744069414584320))))
