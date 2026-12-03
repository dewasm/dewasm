(defun Rt-load-i32-8s (m a)
  (let ((v (aref m a)))
    (if (< v 128) v (+ v 4294967040))))
