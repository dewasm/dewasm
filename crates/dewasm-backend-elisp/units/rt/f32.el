;; Round a double to single precision, to nearest, ties to even.
;; In [2^-126, 2^127) the two subtractions around x * (2^29 + 1) are Veltkamp splitting.
;; They round the significand to 24 bits exactly, since a double carries 53 >= 2 * 24 + 2 bits.
;; Below 2^-126 the rounding happens at the fixed subnormal exponent 2^-149.
;; At or above 2^127 the rounded result can reach 2^128, which is not an f32 but infinity.
(defun Rt-f32 (x)
  (let ((a (abs x)))
    (cond
     ((and (>= a 1.1754943508222875e-38) (< a 1.7014118346046923e38))
      (let ((p (* x 536870913.0)))
        (- p (- p x))))
     ((or (= a 0.0) (= a 1.0e+INF) (isnan x)) x)
     ((< a 1.0) (ldexp (fround (ldexp x 149)) -149))
     (t (let* ((fe (frexp x))
               (r (ldexp (fround (ldexp (car fe) 24)) (- (cdr fe) 24))))
          (if (>= (abs r) (ldexp 1.0 128)) (copysign 1.0e+INF x) r))))))
