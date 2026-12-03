;; X truncated toward zero and clamped to [LO, HI]; a NaN gives 0.
(defun Rt-trunc-sat (x lo hi)
  (cond ((isnan x) 0)
        ((= x 1.0e+INF) hi)
        ((= x -1.0e+INF) lo)
        (t (max lo (min hi (truncate x))))))
