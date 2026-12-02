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
  Such a method loops while the next state stays in its range, so it is called once per visit.
- **States are numbered in breadth-first order of their transitions from state 0.**
  States that pass control to each other then share a group of 256.
  In source order, the two hottest states of the converted unkernel sat in different groups.
  Those are the fetch of a guest instruction and its default handler.
  So 39% of all transitions left a group, each through a method return and a call.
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
| Groups that loop, breadth-first numbering | 1.56 s | 0.25 s |

`cargo xtask record-speed dewasm-java`, one run before and one after, JDK 25, arm64-darwin:

| Workload | Before | After | Change |
| --- | --- | --- | --- |
| `app/sqlite3_query` | 2245.7 ms | 782.1 ms | -65.2% |
| `app/sqlite3_mod_query` | 2171.2 ms | 902.8 ms | -58.4% |
| `wat/call_indirect` | 47.8 ns | 20.7 ns | -56.6% |
| `wat/mem_narrow` | 4.4 ns | 2.9 ns | -33.5% |
| `c/wordcount` | 3.4 ns | 2.7 ns | -21.0% |
| `c/sha256` | 568.2 ns | 511.1 ns | -10.0% |
| Geometric mean of 22 | | | -15.7% |

Every other workload moved by less than 9%.
`app/cowsay` and `app/minigzip` read +2.1%; a median of 10 alternating runs showed neither slower.

The interpreter loop of the converted unkernel (`kwemu`, aarch64 in Zig) gains most from the dispatch:

| Guest workload, median of 3 | Decision 30 | Split changes | Groups that loop | Numbering |
| --- | --- | --- | --- | --- |
| Shell loop, 20,000 iterations | 42.75 s | 10.3 s | 8.9 s | 7.5 s |
| `gzip` of 4 MiB | 23.72 s | 5.0 s | 4.6 s | 4.2 s |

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
  The groups that loop reach 8.9 s with no such cost.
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
  An interpreter loop still pays a `switch` and a call per state transition inside a group.
  The converted unkernel runs its guest 2.6 times slower than the Go output, against 15 times before.
