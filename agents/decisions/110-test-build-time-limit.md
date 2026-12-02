# Decision 110: A Time Limit on Each Compiler Build of the Compiled Backends' Test Suites

Status: **Accepted, 2026-12-02.**
The Codon, Spinel, Go, and Java test suites kill a compiler build at a time limit.
The test then fails.
The limit is 600 s, or 1800 s in a run with the `ultra` category, the same for all four.
`$DEWASM_BUILD_TIMEOUT` sets it, as it does for the speed run.

## Context

These four suites build each program with `codon build`, `spinel`, `go build`, or `javac`.
That build had no bound.
A Codon `ultra` run on 2026-12-02 was stopped by hand.
No `ultra` run of Codon had finished before then.
Spinel's `ultra` run on the same day finished in 242 s.
The compilers can stay in one build for a very long time:

- `codon build` grows faster than the size of a function ([decision 94](94-codon-backend-lowering.md)).
  Issue #311 measured debug builds of the largest apps in tens of minutes.
- A newer Spinel stayed more than half an hour in one pass over the SQLite source.
  The speed run found that, and has bounded its builds since then.
- `go build` of the largest apps put them in the `ultra` category ([decision 48](48-slow-test-speeds.md)).

[Decision 48](48-slow-test-speeds.md) rejected a time budget that skips a case.
A result that depends on time is not one a run can repeat.
[Decision 15](15-tests-fail-not-skip.md) rules out a silent skip.

## Decision

**A build past its limit fails the test, and the limit stands well above the slowest build on record.**
The rule behind it: the limit turns a build that never ends into a loud failure.
It never decides which cases run; the category does.

- **The limit is per run, by the slowest category the run includes.**
  Where the build runs, the case's category is not known.
  `BackendUnderTest::run_bytes` gets only the source.
- **One pair of numbers serves all four backends.**
  In a run without `ultra_slow_test`, the longest build took about a minute on a CI runner.
  On CI's `slow_test` run of `main`, no test binary of the four took more than 93 s.
  So its limit, 600 s, is ten times the longest build.
  A run with `ultra_slow_test` builds the largest apps, so its limit is 1800 s.
  The longest build on record is Go's packed CRuby case: 571 s, alone, from empty caches.
  Go's other CRuby case took 497 s the same way, on 2026-12-02.
  So 1800 s is three times the longest build, and leaves room for a loaded host.
  In the `ultra` run of the same day, Go's whole e2e suite took 1464 s, under 1800 s.
  The suites of Codon and Spinel took 133 s and 166 s; neither builds the largest apps.
  Java's whole crate took 164 s.
  *Changed 2026-12-02: the first limit was 3600 s, set before these builds were measured.*
- **The compiler is killed with every process under it.**
  `codon build` starts `clang++` and `dsymutil`, and `spinel` starts `clang`.
  `go build` starts `compile`, `asm`, and `link`; `javac` is one JVM that starts no process.
  Each process is stopped before its children are listed, and then all are killed.
  They stay in the process group of the test, so an interrupt at the terminal reaches them.
  The code is [`time_limit.rs`](../../crates/dewasm-test-helper/src/time_limit.rs).
- **A killed build leaves only its source in the build cache.**
  The output and every file named after it go, so the next run builds the program again.
  The source stays, since the failure message names the command that reads it.
  The code is `build_cached` in [`build_cache.rs`](../../crates/dewasm-test-helper/src/build_cache.rs).
  The builds of the multi-module cases have no cache, and run under `build_output` with the same limit.
- **One variable sets the limit of one build everywhere.**
  The speed run already read `$DEWASM_BUILD_TIMEOUT`, and both use the same kill.
  So the test suites read it too, with their own defaults.

## Rejected alternatives

- **No limit.**
  A build that never ends holds the run with no message, and someone has to stop it by hand.
- **A limit per case, from the category token at its callsite.**
  The token would have to pass through `BackendUnderTest` in every backend.
  The number only bounds a build that never ends, so the per-run category is close enough.
- **A limit per backend.**
  The slowest builds on record differ by backend, but each is well under both numbers.
  A separate number would only be worth its cost once a backend's real builds come near one.
- **A process group of its own for the compiler, signalled as one.**
  An interrupt at the terminal then does not reach the compiler.
  It keeps running after the test binary has stopped.
  The speed run moved from a group to the tree of processes for this reason.
- **A crate that waits with a time limit, such as `wait-timeout`.**
  It waits on one process, and does not kill the children that keep the output pipes open.

## Consequences

- Positive: an `ultra` run ends, and a build that never ends costs one limit.
- Negative: a loaded host can push a real build past the limit.
  The message names `$DEWASM_BUILD_TIMEOUT`, and a rerun of that case with a larger value passes.
- Negative: in an `ultra` run, a build that never ends fails only after 30 minutes.
- Negative: Spinel's own files of a killed build, `spinel_out_*.c` and its object file, stay in `$TMPDIR`.
- Carry-over: a few tests build one small fixed program with no limit.
  Those are Java's `function_names` and `module_name`, and Go's `vet`.
