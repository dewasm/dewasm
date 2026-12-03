;; requires: rt/trap
;; Also used for the active element segments while instantiating.
(defun Rt-table-init (tab dst elem src len)
  (when (or (> (+ src len) (length elem)) (> (+ dst len) (length tab)))
    (Rt-trap "out of bounds table access"))
  (dotimes (i len)
    (aset tab (+ dst i) (aref elem (+ src i)))))
