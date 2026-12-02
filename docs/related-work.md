# Related Work

dewasm translates WebAssembly into **source code** of many languages from **one shared IR**.
The prior art falls into four groups:

- source-to-source compilers, most with a single target;
- compilers that emit bytecode for one VM;
- runtimes that embed an engine;
- academic work on translating a low-level program into source.

The facts below about other projects were checked on 2026-12-02.
A "last commit" date is that of the default branch.

## Source-to-source compilers

The closest relatives.
Each one has its own IR, runtime, and test harness.

| Project | Target | Notes |
| --- | --- | --- |
| [wasm2c](https://github.com/WebAssembly/wabt/tree/main/wasm2c) (WABT) | C | Official. C99 output, or C11 when the module uses threads. It ships no WASI implementation: every import, WASI included, is a function the embedder implements. Those functions take the instance structure, a per-call-context design dewasm surveyed before settling on import providers. Its stack-flattening scheme is the model for our IR. |
| [w2c2](https://github.com/turbolent/w2c2) | C | C89 output. Implements every WASI Preview 1 function as a C library, and is tested with the specification testsuite. Its testing is the bar dewasm aims at. |
| [wasm2js](https://github.com/WebAssembly/binaryen/blob/main/src/tools/wasm2js.cpp) (Binaryen) | JavaScript | Official; asm.js-flavored output. Also why JS is deliberately *not* a dewasm target. |
| [wasm2go](https://github.com/ncruces/wasm2go) (`ncruces`) | Go | No WASI: imports are Go interfaces the caller implements. Readable output is a stated non-goal. |
| [wasm2go](https://github.com/goccy/wasm2go) (`goccy`) | Go, with Plan 9 assembly | An unrelated project with the same name. Each function gets an assembly body for `amd64` and `arm64`, with a Go fallback for other platforms. It writes `wasi_snapshot_preview1` in Go with the standard library alone, as dewasm writes WASI in each target language. Its README lists 10 `GOOS` values the output builds for. |
| [`rWasm`](https://github.com/secure-foundations/rWasm) | Rust | Research compiler from a USENIX Security 2022 paper (see [Academic work](#academic-work)). Its output is a Rust crate with no `unsafe` code, which the Rust compiler builds into a sandboxed program. |
| [`unwasm`](https://github.com/jasperweyne/unwasm) | PHP | Its README marks it experimental. Last commit 2022-06. |
| [wasm2lua](https://github.com/SwadicalRag/wasm2lua) | Lua | Output depends on the LuaJIT `bit` library. Last commit 2021-12. |
| [Wasynth](https://github.com/SovereignSatellite/Wasynth) | LuaJIT and Luau | Two targets from one project, tested against the specification testsuite. Archived; last commit 2025-09. [Spider](https://github.com/SovereignSatellite/Spider) replaces it and targets the same two. |
| [`wasm2kt`](https://github.com/korlibs/wasm2kt) | Kotlin and Java | Two targets from one project. Its README says output from optimized input has bugs. Archived; last commit 2023-12. |

[`jco transpile`](https://github.com/bytecodealliance/jco) (Bytecode Alliance) takes a component, not a core module.
It writes JavaScript bindings, and the core modules inside stay wasm.
Its `--js` option converts them to JavaScript with wasm2js.
dewasm does not accept the component model, so the two take different input.

## Bytecode compilers: managed runtimes, but not source

These remove the wasm engine like dewasm does, but emit **bytecode for one VM**, not source code.

| Project | Output | Notes |
| --- | --- | --- |
| [`asmble`](https://github.com/cretz/asmble) | JVM bytecode | Last commit 2023-06. |
| [Chicory build-time compiler](https://chicory.dev/docs/usage/build-time-compiler/) | JVM bytecode | Translates each wasm function to a JVM method and stores them as `.class` files. Part of the Chicory runtime, written in Java with no native code. Chicory supports WASI Preview 1. |
| [Endive](https://github.com/bytecodealliance/endive) | JVM bytecode | A fork of Chicory; its Bytecode Alliance repository was created on 2026-05-19. It keeps the build-time compiler and WASI Preview 1. Release 1.3.0 on 2026-11-27. |
| [wasm2cil](https://github.com/ericsink/wasm2cil) | .NET CIL assemblies | WASI support; work in progress. Its README reports a ray tracer and a port of SQLite running on the CLR. That is prior art for SQLite on a managed runtime through wasm, which [`examples/rails`](../examples/rails) does at the source level on Ruby. Last commit 2020-06. |
| [WebAssembly for .NET](https://github.com/RyanLamansky/dotnet-webassembly) | .NET CIL | Maps wasm instructions to CIL at load time, or writes a DLL. The caller implements every import. Release 2.1.0 on 2026-07-14. |
| [WACS](https://github.com/kelnishi/WACS) | .NET CIL | An interpreter and an ahead-of-time compiler to CIL, with a WASI Preview 1 host. |

No .NET tool above emits C# source, so the planned C# backend still has an open niche.

Bytecode is hidden from the target language's tooling.
It cannot be read, patched, or vendored into a repository as a plain file.
It also only exists where the VM has a bytecode format at all.
That rules out Bash and shipping a plain `.rb`/`.py`.

## Runtimes: a different answer to the same question

Each of these runtimes *embeds an engine* next to your program.
They are Wasmtime, Wasmer, `wazero`, wasm3, the Chicory and Endive interpreters, and browser engines.

Two runtimes are written in languages dewasm targets, and need no native code:

- [`pywasm`](https://github.com/libraries/pywasm) is an interpreter in Python with the standard library alone.
  It implements WASI Preview 1; release 2.2.3 on 2026-05-13.
- [Wardite](https://github.com/udzura/wardite) is an interpreter in Ruby, installed as a gem.
  Its README marks WASI Preview 1 support as not complete; release 1.4.1 on 2026-11-26.
  Its author's talk at [RubyKaigi 2025](https://rubykaigi.org/2025/presentations/udzura.html) ran ruby.wasm on it.

Both read the `.wasm` file at run time and run it in an interpreter loop.
dewasm's premise is to need no engine at run time.
The translated program is native source in the host language.
dewasm's output holds no `.wasm` file and no interpreter loop.
A small runtime is bundled inside it.
The [benchmark results](benchmarks/results.md) measure `pywasm` and Wardite on the same programs as dewasm's output.

## Academic work

- [Provably-Safe Multilingual Software Sandboxing using WebAssembly](https://www.usenix.org/conference/usenixsecurity22/presentation/bosamiya) (USENIX Security 2022).
  Bosamiya, Lim, and Parno present `rWasm`, which translates wasm into Rust with no `unsafe` code.
  The Rust compiler then builds the sandboxed program.
  The paper gives an informal proof of the sandbox's safety.
  The paper won a Distinguished Paper Award.
- [A study](https://arxiv.org/abs/2411.02278) of C code recovered from WebAssembly, by Wei-Cheng Wu and 6 others (SecureComm 2024).
  It compares the C output of wasm2c, w2c2, and `wasm-decompile` for correctness and readability.
  On 1,000 generated C programs, wasm2c's output was correct for all, and `wasm-decompile`'s for 649.
  `wasm-decompile` aims at readable output.
  WABT removed it in [June 2026](https://github.com/WebAssembly/wabt/pull/2769).
  dewasm also puts the correctness of generated code before its readability.
- [Emscripten: An LLVM-to-JavaScript Compiler](https://doi.org/10.1145/2048147.2048224) (SPLASH 2011 Companion).
  Alon Zakai's compiler translates LLVM IR into JavaScript source.
  Its Relooper algorithm rebuilds loops and `if` statements from low-level branches.

## What dewasm adds

1. **One IR, many targets.**
   Two compilers above, Wasynth and `wasm2kt`, each emit two related languages; both are archived.
   Every other source-to-source compiler above is single-target.
   dewasm has eight backends, among them Bash, Perl, and Java.
   Here, a new language needs a lowering table and runtime units.
   Then it must pass the shared specification harness.
   So the semantics knowledge (numerics, NaN bit-exactness, trap points) is paid for once.
2. **Source output, deliberately.**
   The output is readable, reviewable, debuggable, and vendorable as a file.
   The run site needs no build toolchain or VM contract.
3. **Targets that cannot run wasm any other way.**
   The defining example is Bash: C/Rust tools running where the only dependency is a shell.
   A search on 2026-12-02 found no wasm runtime written in Bash.
   It found one wasm-to-shell repository, [`portal-co/wasm2sh`](https://github.com/portal-co/wasm2sh), with no translation code yet.
4. **Output for production use, not example output.**
   It bundles a minimal runtime per module.
   Generated artifacts load into one namespace without a name conflict.
   A library mode offers import providers and a default WASI fallback.
5. **Declared, checked conformance.**
   The official testsuite runs on the real target interpreters.
   Every skipped test must be attributable to a feature declared unsupported.
   The generated [support matrix](support.md) holds those declarations.

dewasm stands on this prior work.
These all shaped dewasm's own design:

- wasm2c's translation scheme;
- w2c2's proof that conformance to the specification is reachable;
- the import-binding designs of Node's WASI, wasm2c, and the major runtimes.
