;; SYM is the variable holding the memory string; an imported memory is an alias of it.
;; Growing replaces the string, so every alias sees the new one.
;; The maximum page count sits on the aliased variable's `wasm-max` property.
(defun Rt-mem-grow (sym delta)
  (let* ((var (indirect-variable sym))
         (old (symbol-value var))
         (pages (/ (length old) 65536))
         (new (+ pages delta)))
    (cond ((> new (or (get var 'wasm-max) 65536)) 4294967295)
          ((= delta 0) pages)
          ((condition-case nil
               (progn (set var (concat old (make-string (* delta 65536) 0))) t)
             (error nil))
           pages)
          (t 4294967295))))
