(defun Rt-trap (message)
  (signal 'Rt-trap (list message)))
