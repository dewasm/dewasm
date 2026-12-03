;; requires: rt/f32
(defun Rt-f32-demote (x)
  (if (isnan x) (copysign 0.0e+NaN x) (Rt-f32 x)))
