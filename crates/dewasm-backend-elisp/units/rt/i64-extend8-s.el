(defun Rt-i64-extend8-s (a)
  (let ((v (logand a 255)))
    (if (< v 128) v (+ v 18446744073709551360))))
