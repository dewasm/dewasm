# Decision 76: Memory Units Reduce Their Address and Stored-Value Operands

Status: **Accepted, 2026-08-16.**
Landed for Ruby and Python.
Every memory load/store unit reduces its incoming address modulo 2^32 itself.
A full-width store reduces its value.
The emitters render both operand positions in modular context.
Bash inlines its memory operations (decision 52), and Go and Java compile the operands natively.
Each can adopt the same contract with its own measurement.
The `copy` and `fill` units took the same contract on 2026-12-02 (issue #247).
Spinel runs the Ruby units (decision 106), so the contract holds there too.
Perl took the `copy` and `fill` contract on 2026-12-04 (issue #248); see the consequences.

## Context

Decision 71 skips a site's own result mask under a modular consumer.
But a load/store address and a store value stayed observation points.
The call site masked them (`@m.i32_load(l0 + 4 & 0xffffffff)`).
Two unit-side facts forced that.
The unit's bounds check compares the exact address.
Ruby's `IO::Buffer#set_value(:u32, ...)` raises `RangeError` on an out-of-range value.
After decisions 71 and 75, the converted sqlite3-shell still carries 31,800 `& 0xffffffff` sites.
Most of them feed memory operands.

Wasm defines the effective address as the i32 base reduced modulo 2^32.
The static offset is added without further reduction.
The sum is checked against the memory size.
`memory_trap.wast` binds the reduction.
A store at `memory.size * 0x10000 + (-4)` must succeed: the wrapped address lands back in bounds.
The same shape at `-3..-1` traps.
So the call-site mask in front of the bounds check cannot be dropped.
The reduction has to move, not go away.
A full-width store, by contrast, observes only the value's low bits, so a congruent value is enough.
The narrow stores already reduced the value inside the unit.
Those are `i32_store8`, `i32_store16`, `i64_store32`, and their `o` twins.
The full-width `i32_store`/`i64_store` were the exception.

## Decision

**The unit contract loosens.**
A memory load/store unit's address and stored-value arguments may arrive unreduced.
The unit reduces them.
The deciding criterion is the one from decision 75.
An operation repeated at tens of thousands of call sites is resident in the artifact's ISeq.
It moves into the shared unit, even when the unit then pays it once per call.

Concretely, in the [Ruby](../../crates/dewasm-backend-ruby/units/memory/) and [Python](../../crates/dewasm-backend-python/units/memory/) memory units:

- Every unit reduces the address first.
  The one-argument form does `a &= M32`; the `o` form (decision 75) does `a = (a & M32) + off`.
  That is exactly wasm's effective-address rule.
  It wraps the base, adds the offset without wrapping, then bounds-checks.
- `i32_store`/`i32_storeo` reduce the value with `& M32`.
  `i64_store`/`i64_storeo` use the `Rt.m64` fast path (decision 43).
  So an already-reduced value stays allocation-free.
  Narrow stores were already reducing, and float stores do not touch the value.
- A unit that calls another unit forwards the base and offset separately.
  `f32_loado` calls `i32_loado(a, off)`, not `i32_load(a + off)`.
  That is because the inner unit's wrap must see the base alone.
  Otherwise a base-plus-offset sum crossing 2^32 would wrap back into bounds instead of trapping.
- The emitters render the address and the stored value in `Modular` context.
  The emitters are `mem_call` and the `Stmt::Store` arm.
  They are in [`crates/dewasm-backend-ruby/src/lib.rs`](../../crates/dewasm-backend-ruby/src/lib.rs) and [`crates/dewasm-backend-python/src/lib.rs`](../../crates/dewasm-backend-python/src/lib.rs).
  Which masks then disappear is decision 71's shared guard, unchanged.
- Decision 75's constant fold narrows.
  Base and offset fold only while the sum stays below 2^32.
  There the unit's reduction is the identity.
  A larger sum can never be in bounds.
  It rides as base plus offset through the `o` form.
  So the unit's exact addition reaches the bounds check.

The `copy` and `fill` units take the same contract for every operand.
Wasm reduces each `memory.copy` and `memory.fill` operand modulo 2^32, then checks the bounds.
So the unit reduces `dst`, `src`, and `len` before its bounds check, as a load reduces its address.
`fill` already read only the low byte of its value, so that operand needs no new reduction.
The emitters render all of these operands in `Modular` context.
The per-function dataflow (decision 73) counts a read there as modular, as it counts a store's.

`init`, `grow`, and `read_string` keep the strict contract.
Their call sites still render in masked context, so they never receive an unreduced operand.
They pay no reduction.
Comparisons, call arguments, returns, and every other observation point are unchanged.

Measured on the converted sqlite3-shell (standalone Ruby, Ruby 4.0.4 arm64-darwin).
The workload is a recursive CTE inserting 30,000 rows plus aggregates.
Times are user CPU medians of 3 alternating runs.

| Measure | Before (decision 75) | After | Delta |
| --- | --- | --- | --- |
| `& 0xffffffff` sites | 31,800 | 22,055 | -30.6% |
| Source bytes | 7,870,302 | 7,744,041 | -1.6% |
| ISeq instructions | 1,309,998 | 1,290,623 | -1.5% |
| ISeq `memsize` (bytes) | 44,792,656 | 44,013,944 | -1.7% |
| Workload, plain (s user) | 5.49 | 5.86 | +6.7% |
| Workload, `--yjit` (s user) | 3.01 | 3.05 | +1.3% |

## Rejected alternatives

- **Keep the call-site masks (the current state).**
  It keeps 9,745 resident mask sites on sqlite3-shell.
  A one-instruction reduction inside 46 shared units replaces them.
- **Interval-chosen non-wrapping variants.**
  Emit a wrapping unit only where the address interval cannot prove reduction unnecessary.
  Keep a non-wrapping twin for proven-reduced sites.
  Doubles the unit family again (decision 75 already doubled it for the offset).
  And the proven-reduced case is precisely the cheap one.
  The fast path of `Rt.m64` and a fixnum `&` cost almost nothing when the operand is already reduced.
- **Drop the mask without moving the reduction into the unit.**
  Unsound: `memory_trap.wast`'s wrapped store must succeed.
  An unreduced negative or overflowing address would instead reach the bounds check exact and trap.
  A negative one would instead read the wrong slice in Python.
- **Reduce the `init` operands too.**
  The converted `merman` has 342 `init` calls and no mask inside any of them.
  So the reduction would cost every call and remove nothing.

## Consequences

- Positive: every load, store, `copy`, and `fill` operand is now a modular consumer.
  So decision 71's elision applies there with no new analysis.
  The table above lands as source, ISeq, and mask-count reductions.
- Positive: the `copy` and `fill` step removes their call-site masks on `merman`.
  The artifact is `--target ruby --mode library --no-default-wasi`, measured before and after.

  | Measure | Before | After |
  | --- | --- | --- |
  | `& 0xffffffff` inside `copy` calls (18,768 calls) | 20,145 | 65 |
  | `& 0xffffffff` inside `fill` calls (135 calls) | 60 | 0 |
  | `& 0xffffffff` in the file | 230,739 | 209,761 |
  | Source bytes | 48,787,838 | 48,515,201 |
  | ISeq instructions | 8,283,460 | 8,241,524 |
  | ISeq `memsize` (bytes) | 289,938,696 | 288,250,952 |
  | Render workload, plain (s CPU) | 12.85 | 12.70 |
  | Render workload, `--yjit` (s CPU) | 22.62 | 21.77 |

  The workload renders three diagrams 10 times, after one render to warm up.
  Times are medians of 3 alternating runs on Ruby 4.0.10 `arm64-darwin`.
  The plain runs spread over 0.7 s, so that row shows no change.
  The 838 masks beyond the `copy` and `fill` ones are the dataflow's: more variables qualify.
  The 65 left sit in `select` arms and in products the bound guard keeps.
  The Python artifact loses the same 20,140 call-site masks, and keeps the rest.
- Negative: each unit call pays one reduction even when the operand is already reduced.
  On the sqlite3-shell workload that is +6.7% plain-interpreter and +1.3% `--yjit` user time.
  It is accepted under the criterion above, the same trade as decision 75.
- Carry-over: the stage 2 dataflow is issue #220, decision 73 on its branch.
  It currently removes qualification from a variable read at a store's value or address position.
  Under this contract those reads are modular, so adopting it there lets more variables qualify.
- Perl (issue #248): the `copy` and `fill` units reduce `dst`, `src`, and `len`.
  Perl inlines its loads and stores (decision 91), so no unit takes their operands.
  An inline store reduces its value once.
  A full-width store writes the masked value with no `& mask` of its own.
  A narrow store keeps its reduction, so the value's own result mask goes.
  The load and store address keeps its mask: `memory_trap.wast` checks the wrapped address.
  The table is for this step, which unmasked only the outermost site of an operand.
  [Decision 114](114-perl-mask-elision-integer-model.md) then extended it to nested sites.
  On the converted `sqlite3-shell` (standalone Perl):

  | Measure | Before | After |
  | --- | --- | --- |
  | `& 0xFFFFFFFF` in the file | 52,988 | 32,883 |
  | `& 0xFFFFFFFFFFFFFFFF` in the file | 4,255 | 495 |
  | `& 0xFFFFFFFF` inside `copy` calls (417 calls) | 273 | 62 |
  | `& 0xFFFFFFFF` inside `fill` calls (236 calls) | 94 | 10 |
  | Source bytes | 21,275,661 | 20,901,613 |

  The numbers include the shift-count change of decision 74.
  The masks left in `copy` and `fill` calls sit on operands of an outer `add` or `sub`.
- Carry-over: `copy` could also take a site's additions, as the `o` and `a` units do (issue #247).
  It takes two addresses, so a name must say which one is split, and decision 79 has no rule for that.
  That step waits for its own measurement.
