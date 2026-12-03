;; requires: rt/trap
(defun Rt-i32-div-u (a b)
  (if (= b 0) (Rt-trap "integer divide by zero") (/ a b)))
