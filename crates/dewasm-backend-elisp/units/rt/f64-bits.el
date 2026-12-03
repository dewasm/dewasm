;; The bit pattern of a double.
;; Emacs prints a NaN as its payload without the quiet bit, for example "-5.0e+NaN".
;; Every NaN Emacs holds is quiet, so the quiet bit is set back unconditionally.
(defun Rt-f64-bits (x)
  (let ((a (abs x)))
    (+ (if (< (copysign 1.0 x) 0) 9223372036854775808 0)
       (cond
        ((isnan x)
         (let ((s (number-to-string a)))
           (+ 9221120237041090560 (string-to-number (substring s 0 (string-search "." s))))))
        ((= a 0.0) 0)
        ((= a 1.0e+INF) 9218868437227405312)
        (t (let* ((fe (frexp a))
                  (e (cdr fe)))
             (if (< e -1021)
                 (truncate (ldexp a 1074))
               (+ (* (+ e 1022) 4503599627370496)
                  (- (truncate (ldexp (car fe) 53)) 4503599627370496)))))))))
