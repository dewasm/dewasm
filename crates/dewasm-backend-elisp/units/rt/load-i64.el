;; requires: rt/load-i32
(defun Rt-load-i64 (m a)
  (+ (Rt-load-i32 m a) (* 4294967296 (Rt-load-i32 m (+ a 4)))))
