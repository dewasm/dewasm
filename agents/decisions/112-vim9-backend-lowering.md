# Decision 112: Vim9 Script Backend Lowering

Status: **Accepted, 2026-12-04.**
Implemented in [`crates/dewasm-backend-vim9/src/lib.rs`](../../crates/dewasm-backend-vim9/src/lib.rs) and its `units/`.
The specification harness passes, with 213 assertions in `EXPECTED_FAILURES` (`tests/spec.rs`).
The e2e cases run, the DOOM and NES frames included (`tests/e2e.rs`).
Two items remain:
- the bundled WASI has no file system, so the `Fs` cases and the apps that open a file are not called;
- the WASI conformance harness (decision 36) has no Vim9 script side yet.

## Context

Issue #94 asks for a Vim9 script target, with Bash (decisions 5 and 11 to 13) as the model.
Vim9 script differs from Bash where Bash's choices came from:

| Fact | Bash | Vim9 script |
| --- | --- | --- |
| Integers | signed 64-bit, wrapping | signed 64-bit, wrapping; no bignum |
| Floats | none, so a softfloat | IEEE doubles; no function reads or builds the bits of one |
| Byte arrays | associative arrays of numbers | the blob, one byte for each byte, indexed in place |
| Leaving nested blocks | `break N` | `break` and `continue` of the innermost `while` only |
| Nesting | no limit | at most 10 nested loops in a `def` (E1306) |

Vim compiles a `def` to its own byte code and has no JIT.
So each choice below takes what that byte code runs fastest, once the result is exact.

## Decision

- **An i64 is the signed 64-bit word with the same bits, as Spinel holds it (decision 106).**
  Vim has no integer wider than 64 bits, so the masked-unsigned i64 of decision 2 has no host type.
  `add`, `sub`, `mul`, and `shl` are the host's operators, and an unsigned compare flips the sign bit.
  An i32 stays masked-unsigned, and masks are skipped only through `dewasm_backend::masking`.
- **Floats are Vim floats, an f32 re-rounded by `Rt_F32`.**
  The bit conversions compute the bits from the value, so a NaN reads back as the canonical one.
  That loses 173 assertions in nine files, recorded as `nan-bits` in `EXPECTED_FAILURES`.
- **Memory is one blob, and an integer access with a simple address is inline code.**
  A simple address is a constant or a variable: a load reads its bytes in place.
  A store checks its last byte, then writes in place; so a store past the end writes nothing.
  On the DOOM `--smoke` run this took 1.11 to 1.48 ticks a second.
  Every measurement here is Vim 9.2 on arm64 macOS.
- **Control flow is one `while true` per loop, with `continue` and `break` where Vim allows them.**
  A branch to the innermost loop is `continue`, and one to a label that ends with it is `break`.
  Any other branch sets the register `br`, as the Python lowering does (decision 28).
  A loop of 3,000,000 iterations that repeats by a branch took 0.240 s with the register.
  It took 0.154 s with `continue`.
- **A loop nested 8 deep becomes a nested `def`, called at its place.**
  The nested `def` counts its loops from 0 again, and it shares the variables of its function.
- **The shared passes `fuse` (decision 83) and `licm` (decision 82) run; `extract` (decision 81) does not.**
  `fuse` and `licm` took the DOOM `--smoke` run from 1.58 to 1.68 ticks a second.
  A call of a `def` costs 43 ns, against 85 ns for a loop iteration of two statements.
  So extraction would make each iteration half again as slow, for no JIT to gain from it.
- **Every name is local to the script, and four exported functions are the API.**
  The runtime is then the script's own, so two artifacts coexist (decision 62).
  The module name only names the file, so it must be one identifier (decision 63).
- **A trap, `proc_exit`, and a link error are exceptions with a fixed prefix.**
  `Rt_Call` turns Vim's E979 into the out-of-bounds trap, and E132 into `call stack exhausted`.
- **The bundled WASI is the subset a program without files needs.**
  It covers arguments, environment, clocks, random bytes, standard I/O, and `proc_exit`.
  Every other function returns `ENOSYS`, and a standalone program drops its `--dir` flags.
- **A standalone program runs as `vim -N -u NONE -i NONE -n -X -es -S FILE -- ARGS`.**
  It ends Vim with `cquit`, so the exit status is the program's.

## Rejected alternatives

- **A softfloat, as Bash has.**
  Vim floats are IEEE doubles, so a softfloat would be slower and gain only NaN payloads.
- **A list of numbers for memory.**
  Each element costs a list item, not one byte, and DOOM's memory is several megabytes.
- **i64 as two i32 halves.**
  Every i64 operation would become several, where the host word already wraps as wasm does.
- **The register `br` for every branch.**
  It was 1.6 times slower on the measurement above.

## Consequences

- Positive: the whole specification testsuite runs in about 10 seconds, so CI runs all of it.
- Positive: the DOOM frame snapshot takes about 2.5 seconds, and `examples/doom/vim9` plays the game.
- Negative: a NaN loses its payload and sign when its bits are read.
- Negative: standard input is read in full on the first `fd_read`.
- Carry-over: exception handling and tail calls are rejected at conversion time.
  `try`/`throw` could lower exception handling; tail calls need a trampoline.
- Carry-over: a file system would follow Bash's units, over Vim's file functions.
