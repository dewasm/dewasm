(defun Rt-i64-rotr (a k)
  (let ((k (logand k 63)))
    (logior (ash a (- k)) (logand (ash a (- 64 k)) 18446744073709551615))))
