(defun Rt-load-16 (m a)
  (+ (aref m a) (* 256 (aref m (+ a 1)))))
