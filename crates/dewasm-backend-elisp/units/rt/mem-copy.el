;; requires: rt/mem-check
;; The direction of the loop keeps an overlapping copy correct.
(defun Rt-mem-copy (m dst src len)
  (Rt-mem-check m dst len)
  (Rt-mem-check m src len)
  (if (<= dst src)
      (dotimes (i len)
        (aset m (+ dst i) (aref m (+ src i))))
    (let ((i len))
      (while (> i 0)
        (setq i (1- i))
        (aset m (+ dst i) (aref m (+ src i)))))))
