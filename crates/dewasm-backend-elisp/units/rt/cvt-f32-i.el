;; requires: rt/f32
;; The f32 nearest to the integer V.
;; Above 2^53 the integer is first rounded to odd at 53 bits.
;; Then the double to single step cannot round twice in the wrong direction.
(defun Rt-cvt-f32-i (v)
  (let ((a (abs v)))
    (if (< a 9007199254740992)
        (Rt-f32 (float v))
      (let* ((sh (- (logb a) 52))
             (hi (ash a (- sh))))
        (unless (= a (ash hi sh))
          (setq hi (logior hi 1)))
        (Rt-f32 (ldexp (float (if (< v 0) (- hi) hi)) sh))))))
