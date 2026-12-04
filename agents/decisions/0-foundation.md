# Decision 0: Foundation and Core Architecture

Status: **Accepted, 2026-07-23.**
Recorded afterwards; the decision was made during initial planning and implementation.
The core, the backends, and the specification harness are implemented.
Changed by [decision 10](10-csharp-target.md): C# joins the target list, paired with Java.
Changed on 2026-12-04: self-hosting is no longer a goal, and a criterion replaces the target order.

## Context

Programs compiled to WebAssembly (from C, C++, Rust, ...) normally need a wasm runtime to execute.
Existing source-to-source converters remove that requirement, but each targets one language:

- wasm2c / w2c2 (C)
- wasm2js (JavaScript)
- wasm2go (Go)
- `unwasm` (PHP)
- wasm2lua (Lua)

No tool covers multiple target languages from one code base.
`dewasmify`'s goal is to translate wasm binaries into source code of *many* languages.
So a tool built once (for example, in Rust) can run anywhere the target language runs.
That includes places with no wasm runtime at all, such as a plain Bash environment.

## Decision

- **One shared IR, pluggable language backends.**
  The core decodes, validates, and builds a language-neutral IR (decision 1).
  Each backend is a lowering of that IR plus an embedded small runtime.
  That runtime is written in the target language (`runtime/<lang>/`).
  Adding a language must not require touching the core.
- **Implementation language: Rust**, using the Bytecode Alliance crates.
  They are `wasmparser` for decoding/validation, and `wast`/`wat` for the tests.
- **First-release input scope: Wasm core 1.0, the default C/Rust extensions, and WASI Preview 1.**
  The extensions are those C/Rust toolchains enable by default.
  They are mutable globals, sign-extension, saturating float-to-integer, multi-value, and bulk memory.
  Out of scope: reference types, SIMD, threads, GC, multiple memories/tables, cross-module linking.
  They must be rejected with a clear error.
- **Two output modes**:
  - *library*: a class/module instantiated with an imports object.
    Its exports are exposed to the host language.
  - *standalone*: WASI provided, `_start` called, and the exit code mapped.
- **A target language meets two conditions.**
  Its tools ship no wasm runtime, so a converted module runs where none is.
  Its host lacks something that no existing backend has a lowering for.
  A language that meets only the first stays a candidate.
  Bash is the defining demonstration: it runs C/Rust tools with no machine-specific binary at all.
  Ruby went first to prove the conversion path (implemented).
  JavaScript is left out by choice.
- **Name: `dewasmify`**: the tool strips ("de-") the wasm out of a program.
  Crate, CLI, and repository share the name.
  *Changed by [decision 26](26-rename-dewasm.md) (2026-07-25): renamed to `dewasm`.*

## Rejected alternatives

- **Contributing to or forking the single-language converters**.
  They are six separate code bases with different IRs and test harnesses.
  The economics of one shared IR are the point of this project.
- **JavaScript as an early target**: wasm2js exists, and every JS runtime ships a wasm engine.
  Little value would be added.
  May be revisited later.
- **A fixed order of target languages** (Ruby, Bash, Java, Go, Python, PHP until 2026-12-04).
  It was not followed: PHP has not started, and five languages off the list were added.
  It gave no reason a new language could be checked against.
- **The first condition alone.**
  Under it, a backend can repeat an earlier backend's lowering in a new syntax.
  It adds a language but no design.
- **A self-hosting demonstration**, in which dewasm is compiled to wasm, then converted by itself.
  dewasm built for `wasm32-wasip1` is one more Rust command-line program.
  The `ripgrep` app case already converts one.
- **Naming the project `wasmify`**: reads as "convert *to* wasm" and is already the name of an `npm` package.

## Consequences

- Positive: each backend is "lowering table + runtime + pass the shared harness" (decision 3).
  Semantics knowledge concentrates in the IR and the per-language numeric strategy (decision 2).
- Negative: unsupported-feature errors are part of the UX until Wasm 2.0+ features land.
  Modules using them fail at conversion time, not runtime.
