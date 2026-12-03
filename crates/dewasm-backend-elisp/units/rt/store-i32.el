;; The highest byte is written first.
;; Its `aset` is the bounds check, so an access past the end writes nothing.
(defun Rt-store-i32 (m a v)
  (aset m (+ a 3) (/ v 16777216))
  (aset m a (% v 256))
  (aset m (+ a 1) (% (/ v 256) 256))
  (aset m (+ a 2) (% (/ v 65536) 256)))
