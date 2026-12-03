;; requires: rt/trap
;; The direction of the loop keeps an overlapping copy within one table correct.
(defun Rt-table-copy (dtab stab dst src len)
  (when (or (> (+ src len) (length stab)) (> (+ dst len) (length dtab)))
    (Rt-trap "out of bounds table access"))
  (if (<= dst src)
      (dotimes (i len)
        (aset dtab (+ dst i) (aref stab (+ src i))))
    (let ((i len))
      (while (> i 0)
        (setq i (1- i))
        (aset dtab (+ dst i) (aref stab (+ src i)))))))
