(defun Rt-i64-clz (a)
  (if (= a 0) 64 (- 63 (logb a))))
