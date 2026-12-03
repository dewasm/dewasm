;; requires: rt/store-i32, rt/f32-bits
(defun Rt-store-f32 (m a v)
  (Rt-store-i32 m a (Rt-f32-bits v)))
