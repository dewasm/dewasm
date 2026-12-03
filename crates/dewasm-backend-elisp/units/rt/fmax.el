;; Wasm orders -0 below +0, and a NaN operand gives a NaN.
(defun Rt-fmax (a b)
  (cond ((or (isnan a) (isnan b)) 0.0e+NaN)
        ((> a b) a)
        ((> b a) b)
        ((> (copysign 1.0 a) 0) a)
        (t b)))
