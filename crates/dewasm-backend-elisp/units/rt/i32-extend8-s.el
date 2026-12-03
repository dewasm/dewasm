(defun Rt-i32-extend8-s (a)
  (let ((v (logand a 255)))
    (if (< v 128) v (+ v 4294967040))))
