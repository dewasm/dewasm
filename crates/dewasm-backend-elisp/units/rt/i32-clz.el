(defun Rt-i32-clz (a)
  (if (= a 0) 32 (- 31 (logb a))))
