;; requires: rt/store-i32
;; Store the NUL-terminated UTF-8 forms of STRINGS at BUF and their addresses at PTRS.
(defun Rt-wasi-string-list-get (strings ptrs buf)
  (let ((m (symbol-value Rt-wasi-memory)))
    (dolist (s strings)
      (let ((bytes (encode-coding-string s 'utf-8)))
        (Rt-store-i32 m ptrs buf)
        (setq ptrs (+ ptrs 4))
        (dotimes (i (length bytes))
          (aset m (+ buf i) (aref bytes i)))
        (aset m (+ buf (length bytes)) 0)
        (setq buf (+ buf (length bytes) 1))))
    0))
