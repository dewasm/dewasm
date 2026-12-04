;; A trap two calls below `_start`, for the `--dwarf-line` trap trace.
;; The test generates this file's DWARF line table, so a frame maps to a line of this file.
;; Moving an instruction to another line changes the expected trace.
(module
  (func $divide (param i32) (result i32)
    (i32.div_u
      (i32.const 7)
      (local.get 0)))
  (func $middle (param i32) (result i32)
    (call $divide
      (local.get 0)))
  (func $start (export "_start")
    (drop
      (call $middle
        (i32.const 0)))))
