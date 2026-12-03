;; The highest byte is written first, so an access past the end writes nothing.
(defun Rt-store-16 (m a v)
  (aset m (+ a 1) (% (/ v 256) 256))
  (aset m a (% v 256)))
