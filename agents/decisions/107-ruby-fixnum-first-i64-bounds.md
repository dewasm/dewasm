# Decision 107: Ruby i64 Helpers Compare against a Fixnum Bound First

Status: **Accepted, 2026-12-01.**
Implemented in [`rt/m64`](../../crates/dewasm-backend-ruby/units/rt/m64.rb) and [`rt/s64`](../../crates/dewasm-backend-ruby/units/rt/s64.rb).
Refines [decision 43](43-ruby-i64-mask-fast-path.md): the helper and its call sites stay, and only its tests change.

## Context

Decision 43's `m64` returns an in-range value through `x >= 0 && x <= M64`.
`M64` is a bignum, and the comparison does not allocate, which was decision 43's point.
But YJIT compiles a comparison inline only when both operands are fixnums.
Against `M64` it calls `Integer#<=` in C on every call, even for a fixnum `x`.
`s64` has the same shape against `0x8000_0000_0000_0000`.

The Linux kernel of unkernel, converted to Ruby, made the cost visible.
Its emulator loop is i64 code: 201M `Integer#<=` calls were 47.7% of all C calls under YJIT.
The inputs are mostly fixnums in the applications measured:

| Application | `m64` calls | Fixnum | Bignum in range | Out of range |
| --- | --- | --- | --- | --- |
| sqlite3-shell | 3.0M | 99.0% | 1.0% | 0.0% |
| mruby | 1.2M | 100.0% | 0.0% | 0.0% |
| `rg` | 0.42M | 89.3% | 7.2% | 3.5% |
| unkernel | 104M | 91.0% | 3.0% | 6.0% |
| QuickJS | 0.64M | 61.0% | 36.2% | 2.8% |

QuickJS keeps type tags in the high bits of a 64-bit value, so its values are often bignums.

## Decision

A per-operation helper tests the fixnum case first, against the literal `0x3fff_ffff_ffff_ffff`.
The bignum test follows only for the values the first test lets through:

```ruby
def m64(x) = (x >= 0 && (x <= 0x3fff_ffff_ffff_ffff || x <= M64)) ? x : (x & M64)
```

`s64` returns `x` when `x <= 0x3fff_ffff_ffff_ffff || x < 0x8000_0000_0000_0000`.
The criterion: a hot helper whose common input is a fixnum tests against a fixnum first.
A bignum test stays as the fallback wherever it keeps a value allocation-free.

Measured with `cargo xtask record-speed dewasm-ruby`, one run before and one after.
Ruby 4.0.10, arm64-darwin:

| Workload | `dewasm-ruby` | `dewasm-ruby-yjit` | `dewasm-ruby-zjit` |
| --- | --- | --- | --- |
| Geometric mean of 22 | -0.1% | -0.3% | -0.2% |
| `app/sqlite3_query` | -2.2% | -1.6% | -1.8% |
| `app/sqlite3_mod_query` | -9.0% | -0.8% | -0.0% |
| `wat/i64_alu` | +13.8% | +6.5% | +5.6% |
| `wat/i64_div` | +6.2% | +0.3% | -0.1% |

Every other workload moved by less than 3.5%.
On the converted unkernel, a guest shell loop went from 52.6 to 46.6 s plain.
With YJIT it went from 43.4 to 39.1 s.
QuickJS and `rg` stayed within 1% in both modes, over 3 alternating runs each.
`dewasm-monoruby` runs the same output, and its geometric mean moved +0.6%.
Its JIT already compiles a comparison with a bignum inline, so it has nothing to gain.

## Rejected alternatives

- **Keep decision 43's tests.**
  Every i64 add, subtract, multiply, and shift pays a C call under YJIT, whatever its value.
- **Test only the fixnum bound.**
  `(x >= 0 && x <= 0x3fff_ffff_ffff_ffff) ? x : (x & M64)` drops one test from the bignum path.
  But an in-range bignum then takes `x & M64`, which allocates a new bignum.
  That gives back decision 43's allocation win on the 36% of QuickJS values in that range.
- **Expand the tests at each call site.**
  Decision 43 rejected it for the size of the generated file.
  ISeq size also decides whether YJIT compiles a method at all.
  YJIT skips a method longer than 65,535 words, and the unkernel emulator loop is 66,165 words.

## Consequences

- Positive: a fixnum input pays two inline comparisons instead of one comparison and one C call.
  The sqlite3 workloads gain 1 to 2% with a JIT, and the unkernel loop gains about 10%.
- Negative: a bignum input pays one more comparison than before.
  Under YJIT that comparison also fails a fixnum type check.
  `wat/i64_alu` computes over the whole 64-bit range, so it is 6 to 14% slower.
  No application lost time on CRuby; on `dewasm-monoruby` the 4 applications moved by -3.0% to +2.5%.
- Carry-over: the Spinel backend's `m64` and `s64` are the identity (decision 106).
  Perl and Bash compute in native 64-bit integers, so they have no bignum path to avoid.
  The Python output masks inline with `& 0xFFFFFFFFFFFFFFFF`.
  PyPy and GraalPy cannot hold that mask in a machine word.
  Testing the range first was 95% faster for them in a microbenchmark.
  But sqlite3, `minigzip` and QuickJS stayed within 1% on each of CPython, PyPy and GraalPy.
  So the Python output keeps its masks until an i64-heavy application shows a gain.
