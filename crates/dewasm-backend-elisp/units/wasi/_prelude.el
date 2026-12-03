;; The state of the built-in WASI.
;; `Rt-wasi-memory` is the symbol of the memory variable of the instance that uses the WASI.
;; `Rt-wasi-output` takes a file descriptor and a unibyte string; `nil` writes to the process.
(defvar Rt-wasi-args nil)
(defvar Rt-wasi-env nil)
(defvar Rt-wasi-memory nil)
(defvar Rt-wasi-output nil)
(defvar Rt-wasi-input nil)
(defvar Rt-wasi-input-pos 0)
