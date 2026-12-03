(defun Rt-i32-extend16-s (a)
  (let ((v (logand a 65535)))
    (if (< v 32768) v (+ v 4294901760))))
