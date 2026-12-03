;; requires: rt/mem-check
(defun Rt-mem-fill (m dst val len)
  (Rt-mem-check m dst len)
  (let ((b (logand val 255)))
    (dotimes (i len)
      (aset m (+ dst i) b))))
