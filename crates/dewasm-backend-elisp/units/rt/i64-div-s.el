;; requires: rt/s64, rt/trap
;; Integer `/` truncates toward zero, as wasm's signed division does.
(defun Rt-i64-div-s (a b)
  (let ((sa (Rt-s64 a)) (sb (Rt-s64 b)))
    (cond ((= sb 0) (Rt-trap "integer divide by zero"))
          ((and (= sb -1) (= sa -9223372036854775808)) (Rt-trap "integer overflow"))
          (t (logand (/ sa sb) 18446744073709551615)))))
