;; requires: rt/trap
;; X truncated toward zero, which must lie in [LO, HI].
(defun Rt-trunc-checked (x lo hi)
  (cond ((isnan x) (Rt-trap "invalid conversion to integer"))
        ((= (abs x) 1.0e+INF) (Rt-trap "integer overflow"))
        (t (let ((v (truncate x)))
             (if (or (< v lo) (> v hi)) (Rt-trap "integer overflow") v)))))
