;; requires: rt/load-i32, rt/f32-from-bits
(defun Rt-load-f32 (m a)
  (Rt-f32-from-bits (Rt-load-i32 m a)))
