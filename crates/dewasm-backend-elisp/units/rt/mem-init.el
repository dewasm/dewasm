;; requires: rt/mem-check, rt/trap
;; Also used for the active data segments while instantiating.
(defun Rt-mem-init (m dst data src len)
  (when (> (+ src len) (length data))
    (Rt-trap "out of bounds memory access"))
  (Rt-mem-check m dst len)
  (dotimes (i len)
    (aset m (+ dst i) (aref data (+ src i)))))
