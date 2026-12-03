;; requires: rt/link-error
;; IMPORTS maps a module name to an alist of (NAME . VALUE) or to a function of NAME.
;; A function, global, memory, or table is a function, or the symbol of the variable holding it.
(defun Rt-import (imports module name kind)
  (let* ((provider (cdr (assoc module imports)))
         (value (cond ((functionp provider) (funcall provider name))
                      ((consp provider) (cdr (assoc name provider))))))
    (cond ((null value) nil)
          ((if (eq kind 'func)
               (functionp value)
             (and (symbolp value) (boundp value)
                  (funcall (pcase kind ('global #'numberp) ('memory #'stringp) (_ #'vectorp))
                           (symbol-value value))))
           value)
          (t (Rt-link-error (format "incompatible import type for %s.%s" module name))))))
