;; requires: rt/store-i32
;; Store the count of STRINGS and the size of their NUL-terminated UTF-8 forms.
(defun Rt-wasi-string-list-sizes (strings count-ptr size-ptr)
  (let ((m (symbol-value Rt-wasi-memory)))
    (Rt-store-i32 m count-ptr (length strings))
    (Rt-store-i32 m size-ptr
                  (apply #'+ (mapcar (lambda (s) (1+ (length (encode-coding-string s 'utf-8))))
                                     strings)))
    0))
