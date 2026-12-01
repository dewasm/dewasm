# Decision 108: Java Output Is Shaped for HotSpot's Compiler

Status: **Accepted, 2026-12-01.**
Implemented in [`crates/dewasm-backend-java/src/lib.rs`](../../crates/dewasm-backend-java/src/lib.rs) and its [`units/`](../../crates/dewasm-backend-java/units/).
Refines [decision 30](30-java-backend-lowering.md).
Its split into part methods sharing a frame object stays; how the parts are called changes.
Its `ByteBuffer` view of linear memory is replaced, and a module calls its own table entries typed.

## Context

Java ran the microbenchmarks at 0.9 to 2.5 times `wasmtime`, close to Go.
It ran the sqlite3 application 25 times slower than Go.
The script with 400,000 rows took 6.1 s, and its cost per 100,000 rows was 15 times Go's.
So the gap was in how the large functions run, not in starting the JVM.

JFR put 87% of the samples in the part methods of `sqlite3VdbeExec`.
Decision 30 called every part of a sequence, and a part only skipped its statements under `f.br`.
The VDBE loop thus called hundreds of parts per opcode to skip the code of the other opcodes.

Larger methods do not help, because HotSpot compiles no method over 8000 bytes of bytecode.
With the split threshold raised to 2500 IR nodes, the same script took 90.8 s.
With `-XX:-DontCompileHugeMethods` it took 6.6 s, no faster than before.
With C1 alone it took 183 s: the code relies on C2 to remove most of its cost.

## Decision

The criterion: the output gives HotSpot methods it compiles, and runs no code that does nothing.
A method stays under 8000 bytes, not just under the 64 KB limit of the class file.

- **A sequence of parts ends at the first part that leaves a branch pending.**
  A branch to a frame inside the sequence resolves in the part that holds the frame.
  So a pending branch targets a frame around the whole sequence, and every later part would only skip.
  The parts sit in a labeled block, with `if (f.br != 0) break` after each part that can branch.
- **A split function with a deep crossing dispatches by state.**
  It takes the shared plan of [decision 60](60-ruby-flatten-only-deep-crossings.md) at the same depth, 16.
  Each state is a part method, and a loop calls the one `f.state` names.
  A transition stores the state and sets `f.br` to `-2`, which matches no label.
  So the guards skip the rest of the state, across part methods, as they skip after a return.
  The loop leaves on any other value: `-1` is the return.
  Over 256 states, the `switch` dispatches on the high bits into nested `switch` methods.
- **A `br_table` over dispatch states looks the state up in a table.**
  It applies when every target is a state and moves no value.
  An interpreter loop then makes one indirect jump per instruction instead of two.
  The tables of a function live in its frame class, built once from decimal lists.
  So they add one field reference to the class of the part methods, not one per table.
- **A module calls its own table entries through typed interfaces.**
  Each function type with at most one result gets an interface `Sig{k}` and helpers.
  An entry of a defined function carries it behind that interface, and `call_indirect` calls it unboxed.
  An entry from another module or the host fails the type check and goes through the boxed `Fn`.
  The boxed `Fn` of an entry adapts the typed one through one lambda site per type.
  So building a table creates no more lambda classes than before.
- **Linear memory is read through `MethodHandles.byteArrayViewVarHandle` views of the `byte[]`.**
  `ByteBuffer.checkIndex` alone took 10.6% of the samples after the first change.

The sqlite3 script with 400,000 rows, measured after each change:

| Shape | Time | Cost per 100,000 rows |
| --- | --- | --- |
| Decision 30 | 6.10 s | 1.27 s |
| A sequence ends at a pending branch | 2.50 s | 0.45 s |
| Memory through `VarHandle` | 2.23 s | 0.39 s |
| Deep crossings dispatch by state | 1.64 s | 0.26 s |
| State tables | 1.60 s | 0.25 s |
| Typed `call_indirect` | 1.57 s | 0.25 s |

`cargo xtask record-speed dewasm-java`, one run before and one after, JDK 25, arm64-darwin:

| Workload | Before | After | Change |
| --- | --- | --- | --- |
| `app/sqlite3_query` | 2245.7 ms | 794.4 ms | -64.6% |
| `app/sqlite3_mod_query` | 2171.2 ms | 911.7 ms | -58.0% |
| `wat/call_indirect` | 47.8 ns | 21.6 ns | -54.8% |
| `wat/mem_narrow` | 4.4 ns | 3.0 ns | -31.4% |
| `c/wordcount` | 3.4 ns | 2.9 ns | -13.5% |
| `c/sha256` | 568.2 ns | 492.5 ns | -13.3% |
| Geometric mean of 22 | | | -15.0% |

Every other workload moved by less than 5.3%.
`app/cowsay` read +4.0%, but its median of 10 alternating runs went from 87 to 85.5 ms.

## Rejected alternatives

- **Raise the split threshold.**
  Fewer, larger parts pass HotSpot's 8000-byte limit and run in the interpreter (numbers above).
- **A smaller crossing depth for Java.**
  Its `switch` is a jump table, so a dispatch might pay off at less depth than Ruby's.
  At 4 and 8 the sqlite3 script took 1.66 and 1.64 s, the same as at 16.
- **A transition that jumps with `continue`.**
  Java rejects a statement after a jump as unreachable, and a part method cannot reach the loop.
  The `f.br` value works across part methods with the guards that already exist.
- **One `switch` of up to 512 states.**
  It lets C2 inline the small states into the dispatch loop, which shortens a long run.
  The converted unkernel ran a guest loop in 9.4 s instead of 10.3 s.
  But C2 compiles a case it has not seen as an uncommon trap.
  A new case then recompiles the whole method.
  For sqlite3 that meant 5662 bytes, and the 100,000-row script went from 0.83 to 0.96 s.
  The unkernel shell prompt came 0.3 s later.
- **Frame fields copied into locals inside each part.**
  A part reloads `f` after every call it makes, which locals would avoid.
  The copies on entry and exit cost more: the sqlite3 script took 1.77 s instead of 1.64 s.
- **Globals as primitive fields.**
  The boxed global behind the stack pointer showed in the profile as `Integer.valueOf`.
  Making it an `int` field left the sqlite3 script at the same time.

## Consequences

- Positive: the sqlite3 workloads run 2.4 to 2.8 times faster, and `call_indirect` 2.2 times.
- Negative: a split function holds more methods, one per state on top of its parts.
  `sqlite3VdbeExec` went from 376 part methods to 480.
- Carry-over: imports and exports still pass `Object[]`, so their arguments are boxed.
  An interpreter loop still pays a method return, a `switch` and a call per state transition.
  The 512-state `switch` above is the measured option for that, against a later first answer.
