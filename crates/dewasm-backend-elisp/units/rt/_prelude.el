;; The error symbols every runtime raises.
;; Each is also the name of the function that signals it, where one exists.
(define-error 'Rt-trap "wasm trap")
(define-error 'Rt-link-error "wasm link error")
(define-error 'Rt-exit "wasm exit")
