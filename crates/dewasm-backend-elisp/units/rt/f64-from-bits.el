;; The double of a bit pattern.
;; The reader builds a NaN from its payload, with the quiet bit always set.
(defun Rt-f64-from-bits (b)
  (let* ((e (logand (ash b -52) 2047))
         (m (logand b 4503599627370495))
         (r (cond ((= e 2047)
                   (if (= m 0)
                       1.0e+INF
                     (string-to-number (format "%d.0e+NaN" (logand m 2251799813685247)))))
                  ((= e 0) (ldexp (float m) -1074))
                  (t (ldexp (float (+ m 4503599627370496)) (- e 1075))))))
    (if (>= b 9223372036854775808) (- r) r)))
