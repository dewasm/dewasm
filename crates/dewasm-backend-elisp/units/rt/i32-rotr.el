(defun Rt-i32-rotr (a k)
  (let ((k (logand k 31)))
    (logior (ash a (- k)) (logand (ash a (- 32 k)) 4294967295))))
