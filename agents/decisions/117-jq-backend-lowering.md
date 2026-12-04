# Decision 117: jq Backend Lowering

Status: **Accepted, 2026-12-04.**
Implemented in [`crates/dewasm-backend-jq/src/lib.rs`](../../crates/dewasm-backend-jq/src/lib.rs) and its `units/`.
The specification harness passes, with 179 assertions in `EXPECTED_FAILURES` (`tests/spec.rs`).
The e2e cases run (`tests/e2e.rs`); QuickJS-NG and sqlite3 are in the `ultra` category.
Three items remain:
- the bundled WASI has no file system, so the `Fs` cases and the apps that open a file are not called;
- jq writes text only, so `gzip` and the DOOM frame are not called;
- the WASI conformance harness (decision 36) has no jq side yet.

## Context

[jq](https://jqlang.org/) is a language for JSON, with no mutable state, no jump, and no bitwise operator.
Its numbers are doubles.
It compiles the whole program to its own byte code each time it runs.
This backend follows the Vim9 script backend (decision 112), the model for a backend without files.
jq 1.8.2 has these limits, found by generating programs past each one:

| Limit | Value |
| --- | --- |
| Calls with arguments in one definition | 4095, since each one makes a nested function |
| Byte code of one definition | 65535 units, about one per character of generated text |
| Nesting the parser accepts | about 10000 levels: about 2500 open `as` bindings, or 5000 pipes |

Compile time is the number of definitions times the size of the code after them.
That is because each definition, the 300 builtins included, walks the unbound names after it.
A chain of 1500 definitions that call each other took 7.4 s to compile.
Grouped into nested definitions of 50, the same code took 3.16 s.
Every measurement here is jq 1.8.2 on arm64 macOS.

## Decision

- **The state is one array, the world, which every function takes and returns.**
  jq writes an array in place while one reference holds it.
  So generated code never binds the world or a memory to a variable, which would add a reference.
  A memory, a global, a table, and a segment each own one slot of the world.
  So two instances in one world share an import by its slot.
- **Memory is an array of numbers, one for each 4 bytes.**
  1,000,000 aligned i32 loads and stores took 1.42 s on words and 5.12 s on bytes.
- **An i32 is masked-unsigned, and an i64 is `[HIGH, LOW]`, two i32 halves.**
  A double holds every i32, and every product below 2^53, but not every i64.
  `and` reads a table of the AND of every two bytes, built once in `.[6]`.
  `or` and `xor` are sums less a multiple of the `and`.
- **Floats are jq numbers, an f32 re-rounded by `rt_f32`.**
  jq cannot read the bits of a number, so a NaN reads back as the canonical one.
  That loses 173 assertions in nine files, recorded as `nan-bits` in `EXPECTED_FAILURES`.
  Six more are `multi-memory`, a proposal the backend rejects.
- **A local is a `$` binding, bound again at each assignment.**
  A binding ends with its parentheses, so a value that leaves a construct is spilled to `.[2]`.
  A spill writes one object, `{$a, $b}`, and a reader takes the keys it needs.
  On 1,000,000 iterations, a slot for each variable took 3.76 s and one object 2.21 s.
  An array took 2.02 s, but each reader needs its own; the object lets one write serve several.
  A loop carries a variable it assigns when any code of the function reads it.
- **A branch sets `.[0]` to its target, and the code after it runs under `.[0] == 0`.**
  A loop is a recursive definition with no parameters, which jq runs as a tail call.
  jq's `label` and `break` cannot carry a value out, so they cannot end a block.
- **A jq definition sees only the definitions before it, so functions come callees first.**
  Any other call goes through the instance's dispatcher `run`, a search tree of groups of 64.
- **A long or deep part of a function becomes a definition of its own.**
  It is cut at 16000 characters, or at 16 levels of nesting with 64 statements after them.
  That keeps each definition under the byte code limit and the parser's nesting limit.
  QuickJS-NG converts to 19 MB of jq; it compiles and runs its e2e case in 95 s.
  sqlite3 converts to 26 MB, and its e2e case takes 157 s.
- **The call depth counts a frame by its variables: `1 + variables / 10`.**
  With one count a frame, `skip-stack-guard-page.wast` ran jq out of memory before the limit.
  Its frames hold 1056 variables each, and the limit is 100000.
- **The shared passes `fuse` (decision 83) and `licm` (decision 82) run; `extract` (decision 81) does not.**
  A definition costs compile time in jq, and jq has no JIT to gain from smaller functions.
- **A trap, `proc_exit`, and a link error are jq errors carrying an object, with the world in it.**
  A library caller then sees the state of the memory after the exit.
- **The bundled WASI is the subset of decision 112.**
  Standard output collects in the world and is written when the program ends.
  Standard input is read in full by `-R -s`, before the program starts.
- **A standalone program runs as `jq -n -R -s -j -f FILE --args -- ARGS`.**
  It ends with `halt_error`, so the exit status is the program's.
  jq gives a program no way to read its own file name, so `argv[0]` is `main`, as in awk.

## Rejected alternatives

- **Memory as an array of bytes.**
  It was 3.6 times slower on the measurement above.
- **A slot of the world for each spilled variable.**
  It was 1.7 times slower than one object on the measurement above.
- **One definition for each function, with no cuts.**
  QuickJS-NG then fails to compile: one function's byte code is past 65535 units.
- **One flat chain of definitions, with no dispatcher.**
  Mutual recursion has no order that works, and the chain of 1500 above compiled 2.3 times slower.

## Consequences

- Positive: the whole specification testsuite runs in about 10 seconds, so CI runs all of it.
- Positive: `cowsay` compiles and runs in about 0.6 seconds.
- Negative: a NaN loses its payload and sign when its bits are read.
- Negative: the output is UTF-8 text, so a program that writes binary output cannot run.
- Negative: compile time grows with the program, so QuickJS-NG and sqlite3 are `ultra` cases.
- Carry-over: exception handling and tail calls are rejected at conversion time.
  jq's `try` and `error` could lower exception handling.
- Carry-over: smaller code would cut compile time, for example fewer masks through `masking`.
