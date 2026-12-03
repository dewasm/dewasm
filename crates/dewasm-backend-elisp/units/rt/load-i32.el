(defun Rt-load-i32 (m a)
  (+ (aref m a) (* 256 (aref m (+ a 1))) (* 65536 (aref m (+ a 2))) (* 16777216 (aref m (+ a 3)))))
