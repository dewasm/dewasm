# Decision 30: Java Backend Lowering Conventions

Status: **Accepted, 2026-07-26.**
Implemented in `crates/dewasm-backend-java/src/lib.rs` and `runtime/java/units/`.
The tests are `crates/dewasm-backend-java/tests/{spec,e2e,units}.rs`.
The implementation covers:

- wasm 1.0 with the specification harness passing ([decision 3](3-testing-strategy.md), [decision 16](16-ruby-wasm1-completion.md));
- full WASI Preview 1 including the file system, adopting [decision 14](14-ruby-wasi-file-system.md)'s model;
- the class-splitting scheme that lets the large apps convert and run.
  Those apps are `qjs`, sqlite3, `ripgrep`, CPython, and CRuby.

[Decision 108](108-java-output-for-hotspot.md) changed how the part methods are called.
A sequence of parts now ends at a pending branch, and a deep crossing dispatches by state.
It also replaced the `ByteBuffer` view of linear memory with `VarHandle` views.
And a module now calls its own table entries without boxing.

Numeric conventions are [decision 2](2-numeric-semantics.md)'s.
Java is statically typed with native fixed-width integers and floats.
It carries a hard **64KB-per-method bytecode limit**, though.
This decision records where Java was forced into a different shape from the other compiled backend.
That backend is Go ([decision 29](29-go-backend-lowering.md)); the interpreted ones differ too.
Java is compiled, so it uses [decision 27](27-test-helper-crate.md)'s `run()` override.

## Context

Java gives the native-numerics wins Go has.
The JVM adds constraints no other target has, though:

- **a method is capped at 64KB of bytecode** (`<clinit>`/`<init>` included);
- a string constant is capped at 65535 bytes;
- a class's **constant pool is capped at 65535 entries**.

`cowsay` breaks the first two immediately.
Its largest function lowers to roughly 11.7k statements, and its data segment is 69856 bytes.
So the splitting [decision 10](10-csharp-target.md) predicted is implemented rather than deferred.
Two more facts shaped the design.
First, **unreachable code is a compile error**, unlike Go, which accepts it.
A *missing* return is also a compile error.
That makes Java's reachability model for labelled blocks a problem in both directions.
Second, there are **no tuples, no multi-value returns, and no unsigned integer types**.

## Decision

- **Types.**
  i32/i64 map to `int`/`long` as *signed bit patterns*.
  That is the machine view rather than Ruby/Python's masked-unsigned convention.
  Both denote the same residues.
  Unsigned operations go via `Integer`/`Long.divideUnsigned` and friends.
  This makes wrapping arithmetic, shifts, sign-extension, and stores native.
  f32/f64 map to `float`/`double`.
  Java is strict IEEE with **no implicit FMA contraction**.
  So re-rounding and trap-free division need no helper.
  That makes Java safer here than Go.
  Memory is a `byte[]` with a little-endian `ByteBuffer` view, simpler than VarHandles.
  Effective addresses are computed as unsigned `long`.
  So an address plus offset past 2^31 is bounds-checked exactly.
- **Runtime helpers exist only where the JVM's operation is not wasm's.**
  - Integer `div`/`rem`.
    Java's `/` raises neither the `INT_MIN/-1` overflow trap nor wasm's divide-by-zero message.
  - The trapping and unsigned saturating `trunc_*` operations, since Java's float casts saturate and wrap.
    The signed saturating forms *are* the cast, though.
  - The `Math.*` calls that are not NaN-faithful:
    - `abs`/`copysign` become sign-bit operations that cannot quiet a NaN;
    - the rounding operations and `min`/`max` canonicalize a NaN result;
    - `demote`/`promote` reconstruct the payload;
    - `convert_i64_u` uses round-to-odd.

  Wrapping `add`/`sub`/`mul`/`div` need nothing: HotSpot canonicalizes a NaN operand and never contracts.
- **Control flow uses the branch-register model, not Java labelled blocks.**
  That model is [decision 28](28-python-backend-lowering.md)'s Python design.
  Block/if exits and the function return set a per-function `_br`.
  Statements that follow are guarded by `if (_br == 0)`.
  Only real loops become `while (true)`, with a trailer turning `_br == <loop id>` into `continue`.
  Criterion: **the representation must split across methods** (below).
  A language-level `break` cannot cross a method boundary, while a data-carried `_br` can.
  It also dissolves the unreachable-statement danger.
  That is because no plain mid-sequence `return`/`break` is emitted.
  The function return is register-based (`_ret = v; _br = -1;`) with one tail `return _ret`.
  `Rt.trap`/`exit`/`link_error` are `void` methods that throw, emitted as plain statements.
  (Python emits a native `return` and lets the dead code be; Java cannot.)
- **The dynamic boundary is uniformly boxed.**
  A wasm function value is an `Rt.Fn` (`Object invoke(Object[])`).
  It is used for imports, `call_indirect`, and exports.
  For `call_indirect`, a `Funcref` boxes a structural type string plus the `Fn`.
  **Direct calls to defined functions stay primitive**, though.
  That confines boxing to the edge, as Go's `any` boundary does.
  A multi-value signature returns a boxed `Object[]` for the same reason.
  That is because a JVM method returns only one value.
  Every global is a boxed `Global` cell.
  It is shared rather than copied across an instantiation boundary (decision 16).
  An instance's `Exports` map doubles as a [decision 7](7-import-providers.md) provider.
  That makes `register` and cross-module linking work.
- **An import source is a map or a provider.**
  The imports parameter is `Map<String, ?>`.
  Its value is either a `Map<String, Object>` of name to value or an `Rt.ImportProvider`.
  The provider stands in for the module.
  The provider interface is `Object wasmImport(String name)`.
  The wildcard keeps the parameter source-compatible.
  An embedder's existing `Map<String, Map<String, Object>>` still passes.
  A mixed map can carry a provider.
  `Rt.ImportProvider` also carries a `default void attach(Object instance)`.
  It is called once the instance is built.
  So a provider reaches its memory without a back-reference set up by hand.
  Non-function imports are kind-checked by `instanceof` only.
  As in Go and Ruby, the bundled WASI is built on first *fallback*.
  It is not built at construction and not on first call.
  So `wasi == null` is the honest observable.
- **The `Embedded` runtime is nested in the module class** ([decision 62](62-embedded-runtime-isolation.md)).
  The runtime classes used to be top-level.
  So two artifacts in one package fought over `Rt`/`Memory`/`Table`/`Global`/`WASI`.
  So the bundle is emitted as `static` **nested** classes, the shape `P{k}`/`Elem`/`Frame` already use.
  Java resolves a simple name through outer scopes.
  So unit bodies and every generated `Rt.trap(...)` are untouched.
  Only outside references gain a qualifier (`Program.Rt.Exit`, `Add.Rt.Fn`).
  The `Alias` path intentionally keeps top-level runtime classes.
  So the specification harness's text is unchanged.
  The multi-module shared-runtime composition also keeps one runtime for both modules.
  The two shapes are two scope lists over the same units, differing only in `static`.
- **Exhaustion maps to `StackOverflowError`, which the JVM makes catchable.**
  This is unlike Go's overflow, which ends the process and forced decision 29's recursion guard.
  So `check_exhaust` catches it as Ruby's harness catches `SystemStackError`.
  **No guard is instrumented into generated functions.**
  So specification support leaves shipped output unchanged.
  A mid-call overflow can leave an instance partly changed.
  That is bounded, because each assertion is independent and the whole stack unwinds before the next.
  The harness runs `java -Xss16m` so deep but finite recursions stay under the limit.
  A recursion that never stops still overflows.
- **Execution (`run()` override).**
  The helper compiles `Main.java` with `javac` into a content-addressed cache of class directories.
  It then runs `java -cp <dir> Main`.
  That beats the `java Main.java` source launcher by far on `cowsay`.
  That is because the launcher recompiles in memory on **every** run, about 3.3 s each.
  The cache costs about 2 s once plus about 0.15 s warm.
  `$DEWASM_JAVA`/`$DEWASM_JAVAC` override the toolchain, and a missing one fails loud ([decision 15](15-tests-fail-not-skip.md)).
  One public class (`Main`) per file keeps the `javac` file name contract trivial.
  The runtime classes and the module class are package-private.
  The module class is `Program` in standalone mode ([decision 63](63-module-name-policy.md)).
- **Feature scope**: wasm 1.0 and full WASI Preview 1, `Floats` `Supported`.
  It has decision 14's intended ENOSYS gaps, the same ones the other native backends carry.

### Splitting to fit the JVM's limits

Every split is conditional on size.
So `cowsay`, the specification output, and even `qjs`/SQLite keep the plain single-class shape.
Only larger modules exercise the machinery.

- **Method split (`SPLIT_THRESHOLD`, an IR node count of 900).**
  A function over the threshold has its locals, temps, and `_br`/`_ret` registers hoisted.
  They move into a per-call **frame object**.
  Its body is split at statement-sequence boundaries into numbered part methods.
  Because control flow is the `_br` register rather than a label, the parts are **called unconditionally**.
  An escaped branch makes each later part's guarded statements do nothing.
  That lasts until the owning loop trailer or reset marker consumes it.
  A loop keeps its `while (true)` wrapper in the parent and chunks its body into parts called inside it.
  It repeats this for any nested body over the threshold.
  `cowsay` needs it: 61 of its 640 functions split into roughly 1335 part methods.
- **A `br_table` splits at its case ranges**, since statement boundaries are not always enough.
  CPython's largest interpreter function holds a 3202-target table (issue #142).
  It is one statement whose `switch` alone exceeds 64KB.
  It becomes a range dispatch, budgeted with the same threshold:
  - the index is read once;
  - an out-of-range index goes to the default;
  - then an `if`/`else if` chain goes into part methods that each `switch` over their own range.

  The cost model counts one node per target.
  That is because counting only assignments made a thousands-of-targets table look free.
  That left its function unsplit.
- **Data segments are chunked Base64** (`Rt.data_from_b64`).
  A chunk is 32KB raw, to stay under the string limit.
  Each is materialized in its own `initData{i}()`, so `<init>` never accumulates bytecode that fills data.
  Hexadecimal text was rejected, as it doubles the constant size for no benefit.
  Honest finding: the predicted overflow of many MB does not occur for the fixed-version app binaries.
  `ripgrep`'s largest segment is about 36 chunks at roughly 8 bytes of bytecode each.
  So one method would have been enough.
  The per-segment split is kept as the general bound, always exercised and free.
- **Element segments over the limit move to a nested `Elem` class.**
  `ripgrep`'s 4915-entry `funcref` table exceeded both `<init>`'s limit and the module class's pool inline.
  So a segment over `ELEM_SPLIT` (1024 entries) is built by a nested class with its own pool.
  That class fills it via chunked part methods of `ELEM_PART` (512) entries.
  `qjs` and SQLite (about 550) stay inline.
  One class is not enough for CRuby: each entry costs a pool roughly ten entries.
  They are a lambda's `invokedynamic`, method handle, synthetic method, and called method reference.
  So its 8737-entry table filled one pool alone.
  So the fillers live in `ElemF{c}` classes of at most `ELEM_PER_CLASS` (2048) entries.
  **Reading `javac`'s diagnosis:** CRuby reported "too many constants" 1059 times.
  That is once per class in the nested tree.
  Only the **first** is genuine.
  That is because after one class overflows, `javac` repeats the error for every later class.
  A two-class probe confirmed it, the first class over the limit and the second trivial.
  Splitting the one class over the limit cleared all 1059.
- **Modules over the limit split their functions across nested `P{k}` classes.**
  Moving the element lambdas out was necessary but not sufficient for `ripgrep`.
  That is because its ~7300 functions' literals, method references, and names still overflow one pool.
  Over `FN_PARTITION_THRESHOLD` (2000) defined functions, they become `static` methods.
  Those methods sit in nested `P{k}` classes.
  Each class holds `FN_PER_PARTITION` (1500) functions.
  They take the module instance as their first parameter and are called class-qualified.
  The threshold sits just above SQLite's proven single-class size (about 1970 functions).
  So a module partitions only once it exceeds the largest size measured to fit.
  `zeroperl` has about 2450 functions.
  It is constant-dense enough that it overflowed under the former 3000 bound.
  The conditioning is load-bearing for safety.
  That is because with partitioning off, the output is identical to the unpartitioned shape.
  So the specification suite and `qjs`/SQLite stay on their proven path.
  Only modules the size of `ripgrep` exercise the new one.
  `rg_search_java`'s snapshot, matched exactly, checks it.
  Converting takes about 2 s, and `javac` about 10 s over 5 partition classes.

### WASI: where Java's standard library forced a different shape

- **The file descriptor table** is a `Map<Integer, Object>`.
  A value is one of:
  - an `InputStream`/`OutputStream` (inherited stdio);
  - a `Handle` (a guest-opened file over a seekable `FileChannel`);
  - a `Dir`.

  One `FileChannel` per file gives coherent read/write/seek/tell.
  It also gives positional `pread`/`pwrite` that do not move the channel's own position.
  `O_APPEND` is reproduced by seeking to end before each write.
  That is because FileChannel's APPEND option does not combine with READ or TRUNCATE.
  Preopens are a constructor parameter.
  They get file descriptors in sorted guest-path order, so the assignment is deterministic.
- **The `errno` map keys on exception types, not `errno` values**, because NIO raises `IOException` subclasses.
  `NoSuchFileException` maps to ENOENT, `AccessDeniedException` to EACCES, and so on.
  Everything else maps to EIO.
  This is the honest deviation from the backends reading a raw `errno`.
  Java exposes no distinct exception for EISDIR, ELOOP, or ENAMETOOLONG at open/`stat` time.
  So those surface as EIO unless a system call detects them itself.
  That is why `path_remove_directory`/`path_unlink_file` pre-check `isDirectory`.
  The check reproduces `rmdir`'s ENOTDIR and `unlink`'s EISDIR, which `Files.delete` would otherwise accept.
  Sandboxing is decision 14's discipline expressed with `Path`, applied on every call:
  - join and `normalize()`;
  - `toRealPath()` the parent;
  - check containment again with `startsWith`.

  `wasi_filetype` collapses devices and sockets to "unknown".
  That is because `BasicFileAttributes` cannot tell them apart.
  It reports a piped standard input as file type 4 and a terminal as 2 via `System.console()`.
  So a guest's `isatty` stays false under the piped harness.

## Rejected alternatives

- **Java labelled blocks (`L: { … } break L;`)**: cleaner to read.
  A `break L` cannot cross a method boundary, though.
  So functions over the limit could not be split without first rewriting their control flow.
  That rewrite yields exactly the register form adopted here.
  Correctness under the 64KB limit comes before readability ([decision 1](1-ir-design.md)).
  Labelled blocks also reintroduce the conflict of the unreachable-statement and missing-return rules.
- **A relooper or a large `switch` state machine**: a heavier rewrite, equally independent of depth.
  Decision 28 already proved the register model on `cowsay`.
- **One `callByIndex` dispatch method instead of per-entry lambdas.**
  The same holds for **a big `switch` instead of the `Elem` class**.
  A giant `switch` itself risks the 64KB method limit and needs its own split.
  It does not address the class pool at all.
- **Native `(int)` casts for trapping float-to-integer.**
  Java's cast saturates, so the trapping operations would silently saturate.
  It was accepted as an early gap and closed by the runtime helpers above.
- **Go's recursion guard in specification builds**: unnecessary, as `StackOverflowError` is catchable.
  It would also change generated functions only for the specification build.
- **A record or tuple class per signature for multi-value**: `Object[]` needs no extra generated types.
  It reuses the boxed dynamic-edge convention.
  Its autoboxing cost is already paid at every import, indirect call, and export.
- **Typing the `Global` box (`Global<T>` or a value-type tag)**: Java generics cannot hold a primitive.
  A tag would still not close the function signature gap at the `Rt.Fn` boundary.
  So it only partially narrows an already-documented gap.
- **Subclass chains (`Rg extends RgP1 extends RgP0`) to spread functions without call-site qualification.**
  A base class cannot call a subclass's methods.
  So mutual recursion across partitions would not resolve.
  Declaring every function abstract in the base brings back the pool pressure it was meant to remove.
- **Always partitioning, or always routing element segments through `Elem`.**
  It would change the generated code for already-passing outputs for no benefit.
  Conditioning on size confines the risk to the modules that need it.

## Consequences

- `cowsay` output is identical to the Wasmtime snapshot.
  The standalone, library, WASI (including `Fs`), and `gzip_e2e!` suites match the same snapshots.
  So does the file system app suite.
  `has_wasi_p1` derives true for the full surface.
  So `docs/support.md` shows Java equal to the other native backends.
  Native integers and floats keep the arithmetic and runtime small.
  Strict IEEE avoids Go's FMA and folding fixes.
- The generated file is large: frame classes, part methods, per-statement `_br` guards.
  The boxed `Fn` boundary pays for autoboxing at every import, indirect call, and export.
  One binary yields many classes.
- **Java's import-limits gap is wider than Go's and equals Ruby's.**
  A function value is one uniform `Rt.Fn` carrying no signature, and a `Global` boxes an untyped `Object`.
  So an import of the right *kind* but the wrong *type* is not rejected.
  That covers a mismatched function signature and a global's value type or mutability.
  It also covers a table/memory's limits.
  Its `EXPECTED_FAILURES` list therefore matches Ruby's (imports 28, imports2 2, linking 4).
  It does not match Go's lower counts.
  In Go, a typed assertion catches the function signature and global value type cases.
  `linking0` (1) and `load1` (5) are the shared artefact of an unrelated multi-memory module.
  That module also uses `register`; it is not a cross-module-linking gap.
