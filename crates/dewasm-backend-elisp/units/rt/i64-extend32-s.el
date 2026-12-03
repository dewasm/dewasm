(defun Rt-i64-extend32-s (a)
  (let ((v (logand a 4294967295)))
    (if (< v 2147483648) v (+ v 18446744069414584320))))
