;; `memory.copy` and `memory.fill` operands computed by an `i32.add` or `i32.sub` that wraps.
;; Wasm reduces each operand modulo 2^32 before the bounds check.
;; So a sum past 2^32 can land back in bounds, and a difference below 0 lands far out of it.
;; `_start` reports through `proc_exit`: 1 or 2 for the failing in-bounds case.
;; A trap in an in-bounds case also ends the run, so passing both first writes "ok".
;; The last copy must trap; reaching `proc_exit(3)` means it did not.
(module
  (import "wasi_snapshot_preview1" "fd_write"
    (func $fd_write (param i32 i32 i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "proc_exit" (func $proc_exit (param i32)))
  ;; Exported so Wasmtime can run this fixture as ground truth.
  ;; Its WASI host functions require the guest memory to be exported.
  (memory (export "memory") 1)
  (data (i32.const 0) "\01\02\03\04")
  ;; "ok\n" at 0x300, and the one `iovec` pointing at it at 0x310.
  (data (i32.const 0x300) "ok\n")
  (data (i32.const 0x310) "\00\03\00\00\03\00\00\00")

  ;; With $base at 0xfffffff0, `$base + k` wraps to `k - 16`.
  ;; So the copy reads 4 bytes at 0 and writes them at 0x100.
  (func $copy_wrapped (param $base i32) (result i32)
    (memory.copy
      (i32.add (local.get $base) (i32.const 0x110))
      (i32.add (local.get $base) (i32.const 0x10))
      (i32.add (local.get $base) (i32.const 0x14)))
    (i32.load (i32.const 0x100)))

  ;; The fill writes 3 bytes at 0x200, each the low byte of 0x19b.
  (func $fill_wrapped (param $base i32) (result i32)
    (memory.fill
      (i32.add (local.get $base) (i32.const 0x210))
      (i32.add (local.get $base) (i32.const 0x1ab))
      (i32.add (local.get $base) (i32.const 0x13)))
    (i32.load (i32.const 0x200)))

  ;; The destination `0 - 16` is 0xfffffff0, so the 16-byte copy leaves the memory.
  (func $copy_negative (param $len i32)
    (memory.copy
      (i32.sub (i32.const 0) (local.get $len))
      (i32.const 0)
      (local.get $len)))

  (func (export "_start")
    (if (i32.ne (call $copy_wrapped (i32.const 0xfffffff0)) (i32.const 0x04030201))
      (then (call $proc_exit (i32.const 1))))
    (if (i32.ne (call $fill_wrapped (i32.const 0xfffffff0)) (i32.const 0x009b9b9b))
      (then (call $proc_exit (i32.const 2))))
    (drop (call $fd_write (i32.const 1) (i32.const 0x310) (i32.const 1) (i32.const 0x320)))
    (call $copy_negative (i32.const 16))
    (call $proc_exit (i32.const 3))))
