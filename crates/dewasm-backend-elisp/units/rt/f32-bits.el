;; requires: rt/f64-bits
;; The f32 bit pattern of a double that holds an f32 value.
;; An f32 NaN payload sits in the top 23 bits of the double's payload.
(defun Rt-f32-bits (x)
  (let ((a (abs x)))
    (+ (if (< (copysign 1.0 x) 0) 2147483648 0)
       (cond
        ((isnan x)
         (let ((p (logand (ash (Rt-f64-bits a) -29) 8388607)))
           (+ 2139095040 (if (= p 0) 4194304 p))))
        ((= a 0.0) 0)
        ((= a 1.0e+INF) 2139095040)
        (t (let* ((fe (frexp a))
                  (e (cdr fe)))
             (if (< e -125)
                 (truncate (ldexp a 149))
               (+ (* (+ e 126) 8388608) (- (truncate (ldexp (car fe) 24)) 8388608)))))))))
