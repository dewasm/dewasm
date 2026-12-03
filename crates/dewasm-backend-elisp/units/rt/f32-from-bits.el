(defun Rt-f32-from-bits (b)
  (let* ((e (logand (ash b -23) 255))
         (m (logand b 8388607))
         (r (cond ((= e 255)
                   (if (= m 0)
                       1.0e+INF
                     (string-to-number
                      (format "%d.0e+NaN" (logand (ash m 29) 2251799813685247)))))
                  ((= e 0) (ldexp (float m) -149))
                  (t (ldexp (float (+ m 8388608)) (- e 150))))))
    (if (>= b 2147483648) (- r) r)))
