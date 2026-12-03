(defun Rt-i32-ctz (a)
  (if (= a 0) 32 (logb (logand a (- a)))))
