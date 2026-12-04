# Decision 74: Shift-Count Reduction Folded for Constants, Dropped Only on an Exact-Value Proof

Status: **Accepted, 2026-08-15.**
Landed as `shift_count_mode` in `crates/dewasm-backend/src/masking.rs`.
The Ruby and Python backends use it (`fn shift_count` in each backend's `lib.rs`).
The Spinel backend uses it through the Ruby emitter.
The Perl backend uses it since 2026-12-04 (issue #248).
Its `shr_s` helpers then take a reduced count.
Bash still emits the reduction at every shift site.
It can adopt `shift_count_mode` the same way.
A count that folds to 0 removes the shift since 2026-12-02 (issue #249).
That was a rejected alternative until then; the reasons it now holds are below.

## Context

wasm defines every shift to reduce its count modulo the width.
The backends implement that per site: `x << (c & 31)` for i32, `& 63` for i64 ([decision 2](2-numeric-semantics.md)).
On the converted `sqlite3-shell` (Ruby, standalone) that is 3,672 `& 31` and 942 `& 63` occurrences.
Those counts include the count reductions plus the module's own and-operations.
Almost all count reductions are constant.
wasm code that already reduced the count itself produces doubled forms like `x << (l6 & 63 & 63)`.
There are 13 such sites.
[Decision 71](71-mask-elision-modular-consumers.md) elides representation masks under modular consumers.
Its machinery renders a shift count in the `Modular` context.
That is because the emitted reduction preserves congruence.

## Decision

**A semantic mask is dropped only when it is provably the identity on the exact rendered value.**
Congruence is not enough.
The count reduction is not a representation mask restoring decision 2's invariant.
That is because its result feeds the target's shift operator, which observes the exact count.
A negative count shifts the other way, and one that is too large shifts too far.
So the decision 71 rule (elide under a modular consumer) does not apply.
`shift_count_mode` implements the exact-value rule with three outcomes:

- **Constant count**: fold at conversion time and emit the reduced value with no reduction (`x << 2`).
  A count that folds to 0 emits no shift at all: the site is its operand (`ShiftCountMode::Identity`).
- **Provably in-range count**: the interval bound proves the count's rendering sits in `0..width`.
  Then emit it with no reduction; this removes the doubled reduction above.
- **Anything else**: emit the reduction as before.

**A dropped reduction switches the count to the `Masked` rendering context.**
Under a kept reduction the count may render in the `Modular` context, exposing unmasked intermediates.
That is because the emitted `& (width - 1)` reduces them.
With no reduction emitted, the count must be the exact stored value.
So the count renders in the `Masked` context, and the in-range interval is judged on that rendering.
This is the soundness point.
Consider an interval judged on the `Modular` rendering.
It would accept a count expression whose unmasked value is negative.

**A shift by 0 keeps the operand context its shift gives it.**
The rendered value is then the one `x << 0` had, so the analysis needs no change for it.
That holds for `shl` and `shr_u`: `shl` keeps its result mask decision, and `shr_u` has none.
`shr_s` is the one exception.
Its operand renders in the `Masked` context, and that operand's signed view is congruent to it.
So the site emits that operand with no signed view and no result mask.
The interval analysis bounds the site as that operand, never as its signed view.
A signed-view interval would admit negative values the emitted operand never takes.
An equality rewrite against `0xffffffff` would then pick the candidate -1.

`rotl`/`rotr` are unaffected: their runtime helpers reduce the count internally.
So no per-site reduction exists to fold.

## Rejected alternatives

- **Keep every count reduction (the current state).**
  Constant counts dominate, and their reduction is pure parse, size, and runtime overhead.
  Folding them is free and loses nothing.
- **Fold constants only.**
  Simpler, but leaves the doubled reduction on wasm code that already masked its count.
  The interval machinery of decision 71 detects that with no extra analysis.
- **Judge the interval on the `Modular` rendering.**
  Unsound: a count like `l1 - 1` renders unmasked under decision 71 and can be negative.
  The target's shift operator observes that.
  The `Masked`-context switch is what makes the elision exact.
- **Keep the count-0 shift (`x << 0`), the state from 2026-08-15 to 2026-12-02.**
  At first the identity was left out, since its operand context was an open question.
  The rule above answers that question with one change to the interval analysis.
  So the operator, and for `shr_s` the signed view and the mask, are pure overhead.
- **Rewrite a count-0 shift to its operand in the IR, before the analysis.**
  The operand would then render in its consumer's context, and every backend would get the fold.
  But each backend would have to adopt a new pass for a case `wasm-opt` already removes.
  The fold belongs where constant counts already fold, so only the backends using that path get it.

## Consequences

- Measured on the converted `sqlite3-shell` (standalone Ruby).
  The base is the decision 71 + Python-port state.
  ISeq `memsize` is from `RubyVM::InstructionSequence.compile_file` on MRI 4.0.4, children included.

  | Measure | Before | After |
  | --- | --- | --- |
  | File size | 7,868,630 bytes | 7,839,479 bytes (0.37% smaller) |
  | ISeq instructions | 1,360,259 | 1,351,909 (0.61% fewer) |
  | ISeq `memsize` | 47,212,640 bytes | 46,876,408 bytes (0.71% smaller) |

  `& 31` occurrences drop from 3,672 to 150 and `& 63` from 942 to 289.
  The rest are variable counts the interval cannot bound, plus the module's own and-operations.
- The Perl backend took the rule on 2026-12-04 (issue #248).
  On the converted `sqlite3-shell` (standalone Perl), `& 31` drops from 3,253 to 192.
  `& 63` drops from 802 to 274.
  A kept reduction renders its count in the `Reducing` context of [decision 114](114-perl-mask-elision-integer-model.md).
  `wat/i32_alu` at 2,000,000 iterations runs in 1.39 s user against 1.41 s, Perl 5.44.
  That run includes the store change of decision 76.
- The specification harness (decision 3) binds and passes for both backends.
  The i32/i64 shift trials drive counts through function parameters.
  The counts are 32, 33, 64, and wrapped negatives.
  They check the kept reduction at its boundaries.
  Folded constant counts run for real in the app suites and the converted `sqlite3-shell`.
  The latter has 984 plain `<< 2` sites alone, and its output matches its snapshot.
- Tests of the generated code's shape check all three outcomes and the boundary fold.
  They are `shift_count_reductions_fold_and_elide` in each backend's `mod masks`.
  They also include `shift_count_*` unit tests in `masking.rs`.
- The count-0 identity changes no line of the Ruby or Python output of the cached apps.
  It is checked by `shift_by_zero_is_its_operand` in each backend's `mod masks`.
  It is also checked by `signed_shift_by_zero_is_bound_as_its_masked_operand` in `masking.rs`.
- The consumption table in `bin_operand_context` still calls a shift count modular.
  Backends that render counts through `shift_count_mode` consult it instead.
  A backend that adopts elision without the `Masked`-context switch reintroduces the unsoundness above.
