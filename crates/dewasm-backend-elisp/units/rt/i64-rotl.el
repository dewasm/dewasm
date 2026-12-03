(defun Rt-i64-rotl (a k)
  (let ((k (logand k 63)))
    (logior (logand (ash a k) 18446744073709551615) (ash a (- k 64)))))
