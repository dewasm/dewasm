;; requires: rt/trap
;; A table entry is `nil` or a `(TYPE . FUNCTION)` pair; TYPE is an interned signature symbol.
(defun Rt-table-func (tab i type)
  (let ((e (if (< i (length tab)) (aref tab i) (Rt-trap "undefined element"))))
    (cond ((null e) (Rt-trap "uninitialized element"))
          ((eq (car e) type) (cdr e))
          (t (Rt-trap "indirect call type mismatch")))))
