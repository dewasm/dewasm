(defun Rt-i64-extend16-s (a)
  (let ((v (logand a 65535)))
    (if (< v 32768) v (+ v 18446744073709486080))))
