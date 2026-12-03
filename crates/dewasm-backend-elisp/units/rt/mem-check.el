;; requires: rt/trap
(defun Rt-mem-check (m a len)
  (when (> (+ a len) (length m))
    (Rt-trap "out of bounds memory access")))
