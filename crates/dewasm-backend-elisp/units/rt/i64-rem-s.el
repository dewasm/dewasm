;; requires: rt/s64, rt/trap
;; Integer `%` takes the sign of the dividend, as wasm's signed remainder does.
(defun Rt-i64-rem-s (a b)
  (let ((sb (Rt-s64 b)))
    (if (= sb 0)
        (Rt-trap "integer divide by zero")
      (logand (% (Rt-s64 a) sb) 18446744073709551615))))
