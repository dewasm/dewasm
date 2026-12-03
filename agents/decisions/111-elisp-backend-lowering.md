# Decision 111: Emacs Lisp Backend Lowering

Status: **Accepted, 2026-12-03.**
Implemented in [`crates/dewasm-backend-elisp/src/lib.rs`](../../crates/dewasm-backend-elisp/src/lib.rs) and its `units/`.
The specification harness passes, with 109 assertions in `EXPECTED_FAILURES` (`tests/spec.rs`).
The e2e cases run, the DOOM and NES frames included (`tests/e2e.rs`).
Two items remain:
- the bundled WASI has no file system, so the `Fs` cases and the apps that open a file are not called;
- the WASI conformance harness (decision 36) has no Emacs Lisp side yet.

## Context

Issue #93 asks for an Emacs Lisp target, with Bash (decisions 5 and 11 to 13) as the model.
Emacs Lisp differs from Bash where Bash's choices came from:

| Fact | Bash | Emacs Lisp |
| --- | --- | --- |
| Floats | none, so a softfloat | IEEE doubles; NaN payloads read and print |
| Integers | signed 64-bit, wrapping | fixnums, then bignums with no limit |
| Byte arrays | associative arrays of numbers | unibyte strings, `aref`/`aset` checked |
| Leaving nested blocks | `break N` | `catch`/`throw`, or flags in a `while` |
| Call depth | `ulimit -s` | `max-lisp-eval-depth`; byte code calls byte code without the C stack |

Emacs Lisp code runs as written, or as byte code after `byte-compile`.
Code that is not compiled recurses on the C stack, which a 5000-frame guest recursion overflows.

## Decision

The lowering follows the types of Emacs Lisp, and takes Bash's shape only where Emacs has none.
The criterion: a host type that holds a wasm value exactly is used directly, never emulated.

- **Values are the masked-unsigned convention (decision 2) over Emacs integers.**
  An i64 above the fixnum range is a bignum, so it is exact.
  Masks are skipped only through `dewasm_backend::masking`, with the elision bound at 2^61.
- **Floats are Emacs floats.**
  An f32 result is re-rounded to single precision by `rt/f32`, Veltkamp splitting in the normal range.
  Bit conversions take a NaN through its printed form, `P.0e+NaN`, which keeps the payload and sign.
- **Memory is one unibyte string.**
  An access past its end signals `args-out-of-range`, which `rt/call` turns into the wasm trap.
  The store units write the highest byte first, so a store past the end writes nothing.
- **Control flow is one `while` per loop and a branch register `br`, never `catch`/`throw`.**
  This is Python's lowering (decision 28).
  A statement after a possible branch runs inside `(when (eq br 0) ...)`.
  A loop of 3,000,000 iterations left a block early half the time.
  The register took 0.104 s for it.
  `catch`/`throw` took 0.138 s (Emacs 31.1, byte code, arm64 macOS).
- **`NAME-instantiate` byte-compiles the module's functions when they are not compiled yet.**
  So `emacs --batch -l` of the source runs a deep recursion, and a byte-compiled file skips the step.
  `rt/call` raises `max-lisp-eval-depth` to at least 100000 around a call into the module.
- **An imported memory, global, or table is a `defvaralias` of the exporter's variable.**
  An export of one of them is that variable's symbol, so two instances share the value itself.
- **Every name carries the module name as its prefix: `NAME-` for the API, `NAME--` inside.**
  The Embedded runtime is `NAME--rt-`, so two artifacts coexist (decision 62).
  The module name is used unchanged, and a name outside the grammar is rejected (decision 63).
- **The bundled WASI is the subset a program without files needs.**
  It covers arguments, environment, clocks, random bytes, standard I/O, and `proc_exit`.
  Every other function returns `ENOSYS`, and a standalone program drops its `--dir` flags.
- **A standalone program runs as `emacs --batch -Q -l FILE -- ARGS`.**
  The `--` keeps Emacs from reading `-d` or `--display` among the arguments as its own options.
- **`find_emacs` returns the executable Emacs reports as its own.**
  The `mise` launcher of the `conda` package edits `PATH`, which a guest given `--env PATH` would see.

## Rejected alternatives

- **A softfloat, as Bash has.**
  Emacs floats are IEEE doubles, so a softfloat would be slower and gain only signaling NaNs.
  That loss is 69 assertions in six files, each recorded as `signaling-nan` in `EXPECTED_FAILURES`.
- **`catch`/`throw` for every block and loop.**
  It was 1.3 times slower on the measurement above, and a `catch` is set up on each entry.
- **Byte-compile only at build time, with no step at instantiate.**
  A user who loads the source would then get a C stack overflow on deep recursion, not a slow start.
- **A vector of fixnums for memory.**
  It costs 8 bytes for each byte, and a unibyte string gives the bounds check for free.
- **Signed fixnums for i64, as Spinel has (decision 106).**
  Emacs integers do not wrap at 64 bits, so every operation would still need a mask.

## Consequences

- Positive: the whole specification testsuite runs in about 3 seconds, so CI runs all of it.
- Positive: the DOOM frame snapshot takes about 5 seconds, and `examples/doom/elisp` plays the game.
- Negative: a signaling NaN arrives quiet: as an argument, a constant, a load, or a reinterpret.
- Negative: standard input is read in full on the first `fd_read`.
- Carry-over: exception handling and tail calls are rejected at conversion time.
  `catch`/`throw` could lower exception handling; tail calls need a trampoline.
- Carry-over: a file system would follow Bash's units, over Emacs's own file functions.
