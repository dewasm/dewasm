;; Standard input and output are not seekable.
(defun Rt-wasi-fd_seek (fd _offset _whence _newoffset)
  (if (memq fd '(0 1 2)) 70 8))
