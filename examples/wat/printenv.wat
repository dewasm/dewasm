(module
  ;; `printenv [NAME]...`: with no NAME, writes every environment variable as `NAME=VALUE`.
  ;; With NAMEs, it writes the value of each one that is set.
  ;; Each goes on its own line, and the exit code is 1 when a NAME is not set.
  (import "wasi_snapshot_preview1" "args_sizes_get"
    (func $args_sizes_get (param i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "args_get"
    (func $args_get (param i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "environ_sizes_get"
    (func $environ_sizes_get (param i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "environ_get"
    (func $environ_get (param i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "fd_write"
    (func $fd_write (param i32 i32 i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "proc_exit" (func $proc_exit (param i32)))
  (memory (export "memory") 1)

  ;; 0..7: the `iovec` of a write; 8: its byte count.
  (data (i32.const 16) "\n")
  (global $heap (mut i32) (i32.const 1024))

  (func $alloc (param $size i32) (result i32)
    (local $start i32) (local $end i32) (local $limit i32)
    ;; WASI writes pointer arrays here, and Wasmtime requires them 4-byte aligned.
    (local.set $start
      (i32.and (i32.add (global.get $heap) (i32.const 3)) (i32.const -4)))
    (local.set $end (i32.add (local.get $start) (local.get $size)))
    (local.set $limit (i32.shl (memory.size) (i32.const 16)))
    (if (i32.gt_u (local.get $end) (local.get $limit))
      (then
        (drop (memory.grow
          (i32.shr_u
            (i32.add (i32.sub (local.get $end) (local.get $limit)) (i32.const 65535))
            (i32.const 16))))))
    (global.set $heap (local.get $end))
    (local.get $start))

  (func $strlen (param $s i32) (result i32)
    (local $n i32)
    (block $end
      (loop $next
        (br_if $end (i32.eqz (i32.load8_u (i32.add (local.get $s) (local.get $n)))))
        (local.set $n (i32.add (local.get $n) (i32.const 1)))
        (br $next)))
    (local.get $n))

  (func $write_all (param $ptr i32) (param $len i32)
    (local $written i32)
    (block $done
      (loop $next
        (br_if $done (i32.eqz (local.get $len)))
        (i32.store (i32.const 0) (local.get $ptr))
        (i32.store (i32.const 4) (local.get $len))
        (br_if $done (call $fd_write (i32.const 1) (i32.const 0) (i32.const 1) (i32.const 8)))
        (local.set $written (i32.load (i32.const 8)))
        (local.set $ptr (i32.add (local.get $ptr) (local.get $written)))
        (local.set $len (i32.sub (local.get $len) (local.get $written)))
        (br $next))))

  (func $write_line (param $s i32)
    (call $write_all (local.get $s) (call $strlen (local.get $s)))
    (call $write_all (i32.const 16) (i32.const 1)))

  ;; Returns the value in `entry` (`NAME=VALUE`) when its name is the `length` bytes at `name`.
  ;; Returns 0 otherwise.
  (func $value_of (param $entry i32) (param $name i32) (param $length i32) (result i32)
    (local $i i32)
    (block $compared
      (loop $next
        (br_if $compared (i32.eq (local.get $i) (local.get $length)))
        (if (i32.ne
              (i32.load8_u (i32.add (local.get $entry) (local.get $i)))
              (i32.load8_u (i32.add (local.get $name) (local.get $i))))
          (then (return (i32.const 0))))
        (local.set $i (i32.add (local.get $i) (i32.const 1)))
        (br $next)))
    (if (i32.ne (i32.load8_u (i32.add (local.get $entry) (local.get $length))) (i32.const 0x3d))
      (then (return (i32.const 0))))
    (i32.add (local.get $entry) (i32.add (local.get $length) (i32.const 1))))

  (func (export "_start")
    (local $argc i32) (local $argv i32) (local $count i32) (local $environ i32)
    (local $i i32) (local $j i32) (local $name i32) (local $length i32)
    (local $value i32) (local $status i32)
    (drop (call $args_sizes_get (i32.const 0) (i32.const 4)))
    (local.set $argc (i32.load (i32.const 0)))
    (local.set $argv (call $alloc (i32.mul (local.get $argc) (i32.const 4))))
    (drop (call $args_get (local.get $argv) (call $alloc (i32.load (i32.const 4)))))
    (drop (call $environ_sizes_get (i32.const 0) (i32.const 4)))
    (local.set $count (i32.load (i32.const 0)))
    (local.set $environ (call $alloc (i32.mul (local.get $count) (i32.const 4))))
    (drop (call $environ_get (local.get $environ) (call $alloc (i32.load (i32.const 4)))))

    (if (i32.le_u (local.get $argc) (i32.const 1))
      (then
        (block $done
          (loop $next
            (br_if $done (i32.eq (local.get $j) (local.get $count)))
            (call $write_line
              (i32.load (i32.add (local.get $environ) (i32.shl (local.get $j) (i32.const 2)))))
            (local.set $j (i32.add (local.get $j) (i32.const 1)))
            (br $next)))
        (return)))

    (local.set $i (i32.const 1))
    (loop $next_name
      (local.set $name
        (i32.load (i32.add (local.get $argv) (i32.shl (local.get $i) (i32.const 2)))))
      (local.set $length (call $strlen (local.get $name)))
      (local.set $value (i32.const 0))
      (local.set $j (i32.const 0))
      (block $found
        (loop $next_entry
          (br_if $found (i32.eq (local.get $j) (local.get $count)))
          (local.set $value
            (call $value_of
              (i32.load (i32.add (local.get $environ) (i32.shl (local.get $j) (i32.const 2))))
              (local.get $name) (local.get $length)))
          (br_if $found (local.get $value))
          (local.set $j (i32.add (local.get $j) (i32.const 1)))
          (br $next_entry)))
      (if (local.get $value)
        (then (call $write_line (local.get $value)))
        (else (local.set $status (i32.const 1))))
      (local.set $i (i32.add (local.get $i) (i32.const 1)))
      (br_if $next_name (i32.lt_u (local.get $i) (local.get $argc))))

    (if (local.get $status) (then (call $proc_exit (local.get $status)))))
)
