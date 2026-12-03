;; requires: rt/trap
(defun Rt-i64-rem-u (a b)
  (if (= b 0) (Rt-trap "integer divide by zero") (% a b)))
