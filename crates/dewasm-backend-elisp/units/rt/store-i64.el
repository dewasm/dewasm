;; requires: rt/store-i32
;; The highest byte is written first, so an access past the end writes nothing.
(defun Rt-store-i64 (m a v)
  (aset m (+ a 7) (ash v -56))
  (Rt-store-i32 m a (logand v 4294967295))
  (Rt-store-i32 m (+ a 4) (ash v -32)))
