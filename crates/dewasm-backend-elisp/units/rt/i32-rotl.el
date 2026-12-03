(defun Rt-i32-rotl (a k)
  (let ((k (logand k 31)))
    (logior (logand (ash a k) 4294967295) (ash a (- k 32)))))
