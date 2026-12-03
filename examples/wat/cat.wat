(module
  ;; `cat [FILE]...`: writes each FILE to standard output, in order.
  ;; With no FILE, it copies standard input instead.
  ;; Each FILE is opened in the directory of the first `--dir`, and a leading `/` is ignored.
  ;; A FILE that cannot be opened is reported on standard error, and the exit code becomes 1.
  (import "wasi_snapshot_preview1" "args_sizes_get"
    (func $args_sizes_get (param i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "args_get"
    (func $args_get (param i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "path_open"
    (func $path_open (param i32 i32 i32 i32 i32 i64 i64 i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "fd_read"
    (func $fd_read (param i32 i32 i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "fd_write"
    (func $fd_write (param i32 i32 i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "fd_close"
    (func $fd_close (param i32) (result i32)))
  (import "wasi_snapshot_preview1" "proc_exit" (func $proc_exit (param i32)))
  (memory (export "memory") 1)

  ;; 0..7: the `iovec` of a read or write; 8: its byte count; 12: an opened `fd`.
  (data (i32.const 16) "cat: ")
  (data (i32.const 32) ": cannot open\n")
  (global $first_dir i32 (i32.const 3))
  (global $buffer i32 (i32.const 4096))
  (global $buffer_size i32 (i32.const 4096))
  (global $heap (mut i32) (i32.const 8192))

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

  ;; Returns the WASI error number, 0 on success.
  (func $write_all (param $fd i32) (param $ptr i32) (param $len i32) (result i32)
    (local $errno i32) (local $written i32)
    (block $done
      (loop $next
        (br_if $done (i32.eqz (local.get $len)))
        (i32.store (i32.const 0) (local.get $ptr))
        (i32.store (i32.const 4) (local.get $len))
        (local.set $errno
          (call $fd_write (local.get $fd) (i32.const 0) (i32.const 1) (i32.const 8)))
        (if (local.get $errno) (then (return (local.get $errno))))
        (local.set $written (i32.load (i32.const 8)))
        (local.set $ptr (i32.add (local.get $ptr) (local.get $written)))
        (local.set $len (i32.sub (local.get $len) (local.get $written)))
        (br $next)))
    (i32.const 0))

  ;; Copies `fd` to standard output until its end; returns the WASI error number, 0 on success.
  (func $copy (param $fd i32) (result i32)
    (local $errno i32) (local $read i32)
    (loop $next
      (i32.store (i32.const 0) (global.get $buffer))
      (i32.store (i32.const 4) (global.get $buffer_size))
      (local.set $errno (call $fd_read (local.get $fd) (i32.const 0) (i32.const 1) (i32.const 8)))
      (if (local.get $errno) (then (return (local.get $errno))))
      (local.set $read (i32.load (i32.const 8)))
      (if (i32.eqz (local.get $read)) (then (return (i32.const 0))))
      (local.set $errno (call $write_all (i32.const 1) (global.get $buffer) (local.get $read)))
      (if (local.get $errno) (then (return (local.get $errno))))
      (br $next))
    (unreachable))

  (func $report_cannot_open (param $file i32)
    (drop (call $write_all (i32.const 2) (i32.const 16) (i32.const 5)))
    (drop (call $write_all (i32.const 2) (local.get $file) (call $strlen (local.get $file))))
    (drop (call $write_all (i32.const 2) (i32.const 32) (i32.const 14))))

  (func (export "_start")
    (local $argc i32) (local $argv i32) (local $i i32)
    (local $file i32) (local $path i32) (local $fd i32) (local $status i32)
    (drop (call $args_sizes_get (i32.const 0) (i32.const 4)))
    (local.set $argc (i32.load (i32.const 0)))
    (local.set $argv (call $alloc (i32.mul (local.get $argc) (i32.const 4))))
    (drop (call $args_get (local.get $argv) (call $alloc (i32.load (i32.const 4)))))

    (if (i32.le_u (local.get $argc) (i32.const 1))
      (then
        (if (call $copy (i32.const 0)) (then (call $proc_exit (i32.const 1))))
        (return)))

    (local.set $i (i32.const 1))
    (loop $next_file
      (local.set $file
        (i32.load (i32.add (local.get $argv) (i32.shl (local.get $i) (i32.const 2)))))
      (local.set $path (local.get $file))
      (block $relative
        (loop $strip
          (br_if $relative (i32.ne (i32.load8_u (local.get $path)) (i32.const 0x2f)))
          (local.set $path (i32.add (local.get $path) (i32.const 1)))
          (br $strip)))
      ;; Follow symbolic links, open no flags, and ask for the right `fd_read` (bit 1) only.
      (if (call $path_open
            (global.get $first_dir) (i32.const 1)
            (local.get $path) (call $strlen (local.get $path))
            (i32.const 0) (i64.const 2) (i64.const 0) (i32.const 0) (i32.const 12))
        (then
          (call $report_cannot_open (local.get $file))
          (local.set $status (i32.const 1)))
        (else
          (local.set $fd (i32.load (i32.const 12)))
          (if (call $copy (local.get $fd)) (then (local.set $status (i32.const 1))))
          (drop (call $fd_close (local.get $fd)))))
      (local.set $i (i32.add (local.get $i) (i32.const 1)))
      (br_if $next_file (i32.lt_u (local.get $i) (local.get $argc))))

    (if (local.get $status) (then (call $proc_exit (local.get $status)))))
)
