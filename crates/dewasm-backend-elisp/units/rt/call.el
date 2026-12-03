;; requires: rt/trap
;; Apply F to ARGS, turning the host's own failures into the traps wasm names them.
;; An `aref` or `aset` past the end of a memory string signals `args-out-of-range`.
;; A recursion too deep ends in `excessive-lisp-nesting` or in a byte-code stack overflow.
;; Byte-code calls byte code without the C stack, so the Lisp limit is the one that binds.
(defun Rt-call (f args)
  (let ((max-lisp-eval-depth (max max-lisp-eval-depth 100000)))
    (condition-case err
        (apply f args)
      (args-out-of-range (Rt-trap "out of bounds memory access"))
      (excessive-lisp-nesting (Rt-trap "call stack exhausted"))
      (error
       (if (equal (cadr err) "Bytecode stack overflow")
           (Rt-trap "call stack exhausted")
         (signal (car err) (cdr err)))))))
