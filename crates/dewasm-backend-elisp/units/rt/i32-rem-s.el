;; requires: rt/s32, rt/trap
;; Integer `%` takes the sign of the dividend, as wasm's signed remainder does.
(defun Rt-i32-rem-s (a b)
  (let ((sb (Rt-s32 b)))
    (if (= sb 0)
        (Rt-trap "integer divide by zero")
      (logand (% (Rt-s32 a) sb) 4294967295))))
