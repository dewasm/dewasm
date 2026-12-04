# Decision 114: Perl Mask Elision Through a Perl Integer Model

Status: **Accepted, 2026-12-04.**
Landed as `IntModel::Perl` in [`crates/dewasm-backend/src/masking.rs`](../../crates/dewasm-backend/src/masking.rs).
The Perl backend renders through it in `Gen::expr_in` ([`crates/dewasm-backend-perl/src/lib.rs`](../../crates/dewasm-backend-perl/src/lib.rs)).
It brings [decision 71](71-mask-elision-modular-consumers.md) and [decision 77](77-mask-constant-folds.md) to Perl (issue #248).
The variable dataflow of [decision 73](73-mask-elision-variable-dataflow.md) stays out of Perl.

## Context

The shared mask analysis assumes arbitrary-precision two's-complement integers.
Ruby and Python have them; Perl does not.
A Perl integer is exact while it stays in `[-2^63, 2^64)`.
A `+` past that range yields a float, which loses the low bits.
And `&`, `|`, `^`, and `<<` read their operands as 64-bit unsigned words.
So a negative operand comes out near 2^64:

```perl
(-1 | 0) + 5                  # 1.84467440737096e+19
((-1 | 0) + 5) & 0xFFFFFFFF   # 4294967295, not 4
```

The analysis would expose `x - y` unmasked inside `((x - y) | z) + 5`, and the kept mask cannot repair the float.
Perl also emits i32 `mul`, the i64 `add`/`sub`/`mul`, and `shr_s` through runtime helpers.
Each helper masks its own result, so the analysis has no mask there to skip.

## Decision

**The analysis bounds the value the target holds, not the mathematical result.**
`Elision` takes an `IntModel`; `Unbounded` is the old behavior, and `Perl` changes three things:

- A bitwise or `<<` result outside `[0, 2^64)` is bounded as `[0, 2^64)`.
  That bound is never within the limit, so such a value stays masked unless its consumer reduces it.
- A bitwise operator's operands render masked under a modular consumer (`Elision::operand_context`).
  Under a reducing consumer they stay modular: the consumer's `&` repairs the word.
- The helper sites carry no mask to skip.
  Their operands are modular, since `use integer` wraps modulo 2^64.

The limit stays 2^62, so the sum of two exposed values stays inside Perl's exact range.
The Perl consumers follow from its inline memory access ([decision 91](91-perl-inline-fast-paths.md)).
The narrow stores, the `copy` and `fill` units, and a kept shift-count reduction are reducing consumers.
A load or store address is an observation point, since no unit reduces it.
A full-width store writes its masked value.

## Rejected alternatives

- **Port with the unbounded model.**
  Unsound for the reason above.
  The differential test below finds mismatches with it.
- **Unmask only the outermost site, with masked operands.**
  This was the first step of issue #248, and it is sound with no model.
  It keeps every nested mask: 3,979 more `& 0xFFFFFFFF` on `sqlite3-shell`.
- **`use integer` around inline arithmetic.**
  It makes `>>` arithmetic and comparisons signed, so a masked i64 at or above 2^63 reads as negative.
  Its `do { }` block also costs time at each evaluation.
- **A Perl-only analysis inside the backend.**
  A backend skips masks only through the shared analysis (decision 71).
  One analysis with a parameter keeps the soundness argument in one place.
- **Also adopt decision 73.**
  On Ruby it removed 2.4% of the masks.
  In Perl a variable read at a load or store address cannot qualify, so the share is smaller.
  The within-tree step already measures no change on the SQLite workload.

## Consequences

- Measured on the converted `sqlite3-shell` (standalone Perl).
  "Outermost only" is the first step above; "model" is this decision.

  | Measure | Outermost only | Model |
  | --- | --- | --- |
  | `& 0xFFFFFFFF` in the file | 32,883 | 28,904 |
  | `& 0xFFFFFFFFFFFFFFFF` in the file | 495 | 11 |
  | Source bytes | 20,901,613 | 20,830,636 |
  | SQLite workload, 10,000 rows (s user, median of 7) | 8.01 | 8.06 |
  | `wat/i32_alu`, 2,000,000 iterations (s user, median of 5) | 1.39 | 1.35 |

  Perl 5.44 on an Apple M1 Pro, the two artifacts run alternately.
  The SQLite runs spread over 1.5 s, so that row shows no change.
  Most i64 masks go because Perl's `<<` already wraps modulo 2^64: the mask is the identity there.
- The specification harness (decision 3) passes for Perl, the full list included.
  A manual differential test compared 21,600 random expression results with `wasmtime`, all equal.
  The expressions mix i32 and i64 arithmetic, bitwise operators, shifts, stores, and `memory.fill`.
- The Ruby, Python, Emacs Lisp, and Vim9 output of `sqlite3-shell` is unchanged, byte for byte.
- `mod perl_model` in `masking.rs` and `mod mask_shape` in the Perl backend check the rules above.
- Negative: a change to the shared analysis must now hold under both models.
