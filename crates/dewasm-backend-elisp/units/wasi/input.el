;; The whole of standard input, as a unibyte string read once on first use.
(defun Rt-wasi-input ()
  (or Rt-wasi-input
      (setq Rt-wasi-input
            (with-temp-buffer
              (set-buffer-multibyte nil)
              (when noninteractive
                (let ((coding-system-for-read 'binary))
                  (condition-case nil
                      (insert-file-contents-literally "/dev/stdin")
                    (error nil))))
              (buffer-string)))))
