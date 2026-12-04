# Decision 116: awk Backend Lowering

Status: **Accepted, 2026-12-04.**
Implemented in [`crates/dewasm-backend-awk/src/lib.rs`](../../crates/dewasm-backend-awk/src/lib.rs) and its `units/`.
The specification harness passes on mawk, with 196 assertions in `EXPECTED_FAILURES` (`tests/spec.rs`).
It passes on gawk with the same list.
The e2e cases run on mawk, the DOOM frame included (`tests/e2e.rs`).
The standalone cases run on gawk and the One True Awk too (`tests/other_awks.rs`).
Three items remain:
- the bundled WASI has no file system, so the `Fs` cases and the apps that open a file are not called;
- the C-API cases have no awk driver under `examples/apps/drivers/`;
- the WASI conformance harness (decision 36) has no awk side yet.

## Context

awk is on nearly every Unix host, as part of POSIX.
A target that runs on it reaches hosts where none of the other languages is installed.
The output must run on the three awks in use: mawk, gawk, and the One True Awk.
`mise.toml` installs each, at one version.
POSIX awk differs from the earlier script targets where their choices came from:

| Fact | Vim9 script (decision 112) | POSIX awk |
| --- | --- | --- |
| Numbers | signed 64-bit integers and IEEE doubles | IEEE doubles only; no bitwise operator |
| Byte arrays | the blob | associative arrays of numbers |
| Names | local to the script | one namespace for every function and global |
| Local variables | declared anywhere | extra parameters of the function |
| Errors | exceptions | none; `exit` ends the whole program |
| Leaving nested blocks | `break` and `continue` of the innermost loop | the same |

The three interpreters differ in what they allow:

| Limit | mawk 20260302 | gawk 5.4.2 | One True Awk 20261106 |
| --- | --- | --- | --- |
| Recursion before a crash, at a C stack of 8 MB | 50,000 runs; 100,000 crashes | 1,000,000 runs | about 5,000 |
| Arguments and locals of one call | no limit, but the locals go on a stack of 1024 cells unchecked | no limit | 50 |
| String literal | under 8192 bytes | no limit | no limit |
| Negative zero | kept | kept | turned into +0 by every assignment |
| Division by zero | infinity or NaN | an error | an error |

Every measurement here is on arm64 macOS, a median of runs on a machine with other load.
QuickJS computing `fib(20)` took 1.8 s under mawk, 4.3 s under gawk, and 4.9 to 6.2 s under nawk.
The DOOM frame snapshot took 3.7 s, 12.0 s, and 18.1 s.
So the tests run mawk, and each choice below takes what mawk runs fastest, once the result is exact.

## Decision

- **An i32 is a masked-unsigned double, and an i64 is two of them, the low and the high word.**
  A double holds every i32 exactly but no i64, and awk has no wider type.
  A function returns the low word of an i64 and leaves the high word in `DEWASM_H`.
  Masks are skipped only through `dewasm_backend::masking`, with the integer model of a 2^53 bound.
- **The i32 mask is `% 4294967296`.**
  Over 3,000,000 additions it took 0.11 s under mawk.
  `x - int(x / M) * M` took 0.16 s, and a compare and subtract took 0.15 s.
  An operand that may be negative is masked as `(x % M + M) % M`.
- **AND, OR, and XOR go through a table of 8-bit ANDs.**
  POSIX awk has no bitwise operator; gawk's `and` is not in the One True Awk or mawk.
  An AND with a constant mask of low bits is a `%` instead.
- **Floats are awk numbers, an f32 re-rounded by `Rt_F32`.**
  The bit conversions compute the bits from the value, so a NaN reads back as the canonical one.
  That loses 173 assertions in nine files, recorded as `nan-bits`, the same count as Vim9 script.
  A value from or for the host goes through `* 1`, since `+ 0` turns -0 into +0.
  A division whose divisor may be 0 goes through `Rt_Fdiv`, since gawk and nawk stop on it.
- **Memory is an array of 32-bit words.**
  An aligned i32 access is inline code, one array element.
  A byte access reads its word and takes the byte through a table of powers of 2.
  Over 1,000,000 i32 loads, a word array took 0.08 s under mawk, and a byte array took 0.13 s.
- **Every name starts with the module name: `NAME__` inside, `NAME_` for the host.**
  Units write `Rt_` and `Api_`, and the bundler replaces them.
  So two artifacts read into one program define different names, and they coexist (decision 62).
  The module name is then an identifier, used unchanged (decision 63).
- **A trap sets the global `DEWASM_TRAP`, and each function reads it where it can matter.**
  awk has no exception, and `exit` ends the program, so a library host could not go on.
  A function reads the flag before its next effect: a store, a call, a `global.set`, or a branch back.
  A recursive function reads it right after each call that may trap.
  A read per loop iteration made a loop of 3,000,000 iterations 17% slower: 0.14 s against 0.12 s.
- **A call past 20,000 nested calls of recursive functions traps as `call stack exhausted`.**
  Only the functions in a cycle of the call graph count, so the rest pay nothing.
  20,000 is under mawk's crash, and it is 4 times the 5,000 frames of the deep recursion case.
- **A function keeps its least used locals in the local array `sv` past 50 names in one call.**
  A call counts its arguments and the names of the function, so each parameter counts twice.
  That is the limit of the One True Awk; mawk also writes past its stack with a few thousand locals.
  Under mawk, QuickJS took 7.89 s with the limit and 7.87 s without it: within the noise.
- **Data goes out in string literals of 512 items**, under mawk's limit of 8192 bytes.
- **Control flow is one `while (1)` per loop, with `continue` and `break` where awk allows them.**
  Any other branch sets the register `br`, as the Vim9 script lowering does (decision 112).
- **The shared passes `fuse` (decision 83) and `licm` (decision 82) run; `extract` (decision 81) does not.**
  `fuse` and `licm` took the DOOM frame from 3.89 s to 3.72 s under mawk.
  A call cost 10 ns against 40 ns for a loop iteration of one statement.
  So extraction would make each iteration a quarter slower, for no JIT to gain from it.
- **A host provides function imports through one hook, `NAME_import(module, name, args)`.**
  awk has no function values, so the host cannot pass a function in.
  The host marks the imports it provides in an array, and the others fall back to the bundled WASI.
- **The bundled WASI is the subset of decision 112.**
  It covers arguments, environment, clocks, random bytes, standard I/O, and `proc_exit`.
  Every other function returns `ENOSYS`, and a standalone program drops its `--dir` flags.
  Output bytes go through a table of octal escapes, and a NUL through `printf "%c", 0`.
  Standard input comes through `od`, which reads every byte under any character encoding.

## Rejected alternatives

- **gawk only.**
  Its `and`, `or`, `xor`, and `strtonum` would remove the AND table.
  The target is the awk a host already has, which is mawk on Debian and the One True Awk on BSD.
- **A string of hexadecimal digits for an i64.**
  Every i64 operation would parse and print, where two words take plain arithmetic.
- **A byte array for memory.**
  It was 1.6 times slower for an i32 load, and wasm code loads more words than bytes.
- **`exit` for a trap.**
  A library host could not go on after a trap, and a standalone program needs the trap's message.
- **A check of the trap flag after every call.**
  It was 17% slower on a tight loop, and the next effect or branch reads the flag anyway.
- **Imported memories, tables, and globals.**
  awk has no reference that two modules could share: an array cannot be assigned or returned.
  So the backend rejects them, and the specification harness does not link registered modules.
  That loses 17 assertions, recorded as `linking`.

## Consequences

- Positive: the whole specification testsuite runs in about 2.5 seconds, so CI runs all of it.
- Positive: the output runs on all three awks; gawk passes the specification harness too.
- Positive: the DOOM frame snapshot takes about 3.7 seconds under mawk.
- Negative: a NaN loses its payload and sign when its bits are read.
- Negative: on the One True Awk, a negative zero reads as a positive one.
  A function of more than 24 parameter words cannot be called there.
  A recursion 20,000 deep needs a C stack of 64 MB there.
- Negative: standard input is read in full on the first `fd_read`, so the QuickJS REPL case is not run.
- Negative: the clocks count whole seconds, through `date +%s`.
- Carry-over: exception handling and tail calls are rejected at conversion time.
- Carry-over: the C-API cases need awk drivers, and a file system would need units over `getline`.
