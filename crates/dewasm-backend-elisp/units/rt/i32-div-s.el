;; requires: rt/s32, rt/trap
;; Integer `/` truncates toward zero, as wasm's signed division does.
(defun Rt-i32-div-s (a b)
  (let ((sa (Rt-s32 a)) (sb (Rt-s32 b)))
    (cond ((= sb 0) (Rt-trap "integer divide by zero"))
          ((and (= sb -1) (= sa -2147483648)) (Rt-trap "integer overflow"))
          (t (logand (/ sa sb) 4294967295)))))
