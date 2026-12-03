# Decision 113: Remove the NES Example and Its Frame Test

Status: **Accepted, 2026-12-04.**
`examples/nes`, its build script, its wrapper source, and its frame snapshot are removed.
The `nes_frame` case leaves every backend's e2e suite.
The `test-wasmtime-nes-frame` command leaves `xtask`.
On Codon, the two `cowsay` cases move from `ultra` to `slow` in their place.
This replaces [decision 59](59-nes-example-agnes.md).

## Context

[Decision 59](59-nes-example-agnes.md) added the NES example in the shape of the DOOM example ([decision 50](50-doom-example-shape.md)).
It gave two things DOOM does not: a ROM chosen at run time and an empty import section.
Both are small differences to a reader who meets the two examples side by side.
Both show the same claim: one wasm module, converted once, run by a native frontend per language.

The cost grew with every backend.
A new backend needs a NES frontend and a NES frame glue in its `e2e.rs`.
The Emacs Lisp and Vim9 script backends (decisions [111](111-elisp-backend-lowering.md) and [112](112-vim9-backend-lowering.md)) added the glue but no frontend.
The ROM is also fetched from another site, and that site has gone away once already.

The frame test had one role no other case filled.
On Codon, a case's cost is the `codon build` of its artifact, and CI keeps no build cache.
`nes.wasm` (24 KB) was the only app cheap enough for the `slow` category.
The `cowsay` cases were in `ultra` because `cowsay` was then the Rust clone from the Wasmer registry.
Since then, `cowsay` is our own C program, 39 KB of wasm.

## Decision

Remove the example and its test together, and give the Codon `slow` place to `cowsay`.
On 2026-12-04, with no build cache, `cowsay_args` took 4.5 s on Codon and `nes_frame` 4.8 s.
The two `cowsay` cases share one converted artifact, so they share one build.

Criterion: *an example stays only while it shows something the other examples do not.*
*A test it carries stays only while no cheaper case covers the same ground.*
Here the example repeats DOOM, and `cowsay` covers the one place the test was needed.

## Rejected alternatives

- **Remove the frontends and keep the frame test.**
  The test then needs the fetched ROM, the wrapper source, and nine glues for no example.
  Its one unique place, Codon's `slow` category, is filled by `cowsay`.
- **Keep the example and leave the new backends without a frontend.**
  An example whose frontends cover only some backends shows less than DOOM, which covers all of them.

## Consequences

- Positive: a new backend needs one game frontend and one frame glue, for DOOM only.
- Positive: the app cache no longer fetches from a site that has failed before.
- Negative: no test runs a long CPU-emulator loop any more.
  Codon's CI no longer checks state built up over a long run; `cowsay` ends quickly.
  The specification harness checks each instruction.
  `minigzip` runs a long loop on the other backends.
- Carry-over: decisions [58](58-ruby-branch-by-value.md), [60](60-ruby-flatten-only-deep-crossings.md), and [81](81-loop-body-extraction.md) tuned Ruby on `nes.wasm`.
  Those measurements stand as records; they cannot be re-run from this repository.
