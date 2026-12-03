;; Write the unibyte string DATA to the file descriptor FD, 1 or 2.
;; In batch mode `send-string-to-terminal` writes standard output without any encoding.
(defun Rt-wasi-write (fd data)
  (cond (Rt-wasi-output (funcall Rt-wasi-output fd data))
        ((= fd 1) (send-string-to-terminal data))
        (t (mapc #'external-debugging-output data))))
