;; requires: rt/load-16
(defun Rt-load-i32-16s (m a)
  (let ((v (Rt-load-16 m a)))
    (if (< v 32768) v (+ v 4294901760))))
