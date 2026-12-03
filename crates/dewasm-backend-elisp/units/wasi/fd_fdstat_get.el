;; requires: rt/store-i32, rt/store-i64
;; Standard input and output are character devices with every right.
(defun Rt-wasi-fd_fdstat_get (fd buf)
  (if (not (memq fd '(0 1 2)))
      8
    (let ((m (symbol-value Rt-wasi-memory)))
      (Rt-store-i32 m buf 2)
      (Rt-store-i32 m (+ buf 4) 0)
      (Rt-store-i64 m (+ buf 8) 536870911)
      (Rt-store-i64 m (+ buf 16) 536870911)
      0)))
