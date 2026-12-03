(defun Rt-load-i64-8s (m a)
  (let ((v (aref m a)))
    (if (< v 128) v (+ v 18446744073709551360))))
