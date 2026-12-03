(defun Rt-i64-ctz (a)
  (if (= a 0) 64 (logb (logand a (- a)))))
