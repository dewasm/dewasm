# Decision 115: Map a Trap's Frames to Source Lines in the Standalone Main

Status: **Accepted, 2026-12-04.**
Issue #103 asked whether a stack trace of a converted program can name the original source line.
With `--dwarf-line`, the standalone main of six backends now prints a trap's frames.
Those are Ruby, Python, Perl, Bash, Go, and Java.
Each frame names its generated function and the source line of its marker.
The core and loop extraction also place markers where the frames need them.
Output converted without the flag is unchanged.

## Context

[Decision 38](38-dwarf-line-back-mapping.md) puts `Stmt::SourceLine` markers in the IR.
Go rendered them as `//line` directives, which its compiler and its stack traces honor.
The other backends rendered a comment or nothing, which a person reads but no program uses.
A trap printed `trap: <message>` and nothing about where it happened.

Most of the hosts give the generated line of every frame when an error is raised:

| Host | Frames at a trap | Measured on 2026-12-04 |
| --- | --- | --- |
| Ruby | `Exception#backtrace_locations` | Ruby 4.0.10 |
| Python | `traceback.extract_tb` | Python 3.15.2 |
| Perl | `caller`, in a `__DIE__` handler | Perl 5.44.0 |
| Bash | `BASH_LINENO` and `FUNCNAME`, in a wrapper around the trap function | Bash 5.3 |
| Java | `Throwable#getStackTrace` | OpenJDK 25.0.5.1 |
| Go | `runtime.Callers`, in the deferred handler that recovers the trap | Go 1.27.4 |
| Spinel | none: `backtrace` is always empty | `spinel` 13ec486 |
| Codon | none: no `traceback` module; a `-debug` build prints definition lines | Codon 0.20.8 |

## Decision

**The generated file is the table.**
At a trap, the standalone main takes each frame whose file is the generated file.
It reads that file and searches up from the frame's line for the nearest marker comment.
The search stops at the first line of the frame's function, or at a line at column 0.
A frame with no marker in that range is left out, such as a frame of the runtime.
The main prints `    at <function> (<file>:<line>)` per frame, innermost first, after the `trap:` line.

The code is in the `rt/source_trace` unit of each backend, for example [the Ruby one](../../crates/dewasm-backend-ruby/units/rt/source_trace.rb).
The main seeds it only when the module has markers ([`has_source_lines`](../../crates/dewasm-backend/src/lib.rs)).
Perl adds the frames to the trap object in [`rt/record_trap_frames`](../../crates/dewasm-backend-perl/units/rt/record_trap_frames.pl), its `__DIE__` handler.
Bash wraps its trap function in the main, and now renders markers as comments.
A Spinel dialect has `has_backtraces: false` and prints no trace.

Java now renders markers as `// file:line` comments ([`rt/source_trace`](../../crates/dewasm-backend-java/units/rt/source_trace.java)):

- The search stops at a method declaration, since a class nests its methods at several depths.
- The file is `Main.java` in the directory of the class files, or the source the launcher ran.
- A part method or a state of a split function starts with the marker in effect there.
  [`CodeWriter::marker_line`](../../crates/dewasm-backend/src/lib.rs) records the last marker of each writer.
  The backend restates the marker when a writer's last one differs.
- Jump threading does not count marker lines, so the same states are copied.

**Go's compiler is the table.**
Its `//line` directives already give each frame its source position, so Go reads no file.
The deferred handler walks `runtime.Callers` ([`rt/source_trace`](../../crates/dewasm-backend-go/units/rt/source_trace.go)).
It keeps the frames in package `main` that name a file other than the generated one.
Two changes make the positions right ([`lib.rs`](../../crates/dewasm-backend-go/src/lib.rs)):

- Go counts the lines after a `//line` directive on from its line.
  So each later line that can panic or call starts with `/*line :L:C*/`, which restates the position.
  With a column and no file name, the directive keeps the file of the last one.
- Before each function and after the last one, `//line :1` ends the position.
  Without it, a function's code before its first marker took the last marker of the one before.
  The code after the last function, such as `main`, also took it, and printed as a source frame.
  A frame after it names the file `??`, and the trace leaves it out.

**A marker is placed where the search needs it** ([`func.rs`](../../crates/dewasm-core/src/func.rs)):

- A call statement takes the position of its `call`, which is the position of every frame that calls.
- Any other statement takes the position of its first folded operator that can trap.
  Before, it took the position of the operator that emitted it, such as a `local.tee` on the next line.
- A `block`, `loop`, or `try_table` takes no marker at its `end`.
  That marker sat above the body in the text, before the body's own markers.
  It moved the first statements of the body to its position, and hid the next change point.
  An `if` takes its marker at the `if` operator, for the line of its condition.
- Loop extraction ([`extract.rs`](../../crates/dewasm-backend/src/extract.rs)) starts an extracted function with the marker in effect there.
  It puts the region's last marker after the call, so the statements after it keep their positions.

Criterion: *a frame maps through data the program already has, at no cost to a run without a trap.*
The markers stay comments, and the search runs only after a trap.

### Measurement

Each site's line is compared with the DWARF row of its instruction, the line Wasmtime prints for it.
A call site is a `call` instruction; a trap site is a load, a store, a divide, or `unreachable`.
The cached `cowsay-debug.wasm` and the official `ruby.wasm` 2.10.1 (CRuby) were measured.
The Ruby output measures the comment markers, which Python, Perl, Bash, and Java share:

| Module | Sites with a DWARF row | Same line before | Same line after |
| --- | --- | --- | --- |
| `cowsay-debug.wasm`, calls | 706 | 706 | 706 |
| `cowsay-debug.wasm`, traps | 1,712 | 1,639 | 1,698 |
| CRuby, calls | 82,132 | 80,414 | 80,462 |
| CRuby, traps | 330,626 | 306,524 | 319,075 |

Every remaining CRuby call site names another file, where the compiler inlined code.
The search now finds a marker for every site with a DWARF row.
Before, it found none for 26 CRuby trap sites.
CRuby gains 1,789 markers (0.6%), with the extraction markers included.

The Go output measures the position the compiler gives each site.
A Go trap site also counts a store's bounds check, so the trap counts differ from the table above.

| Module | Sites with a DWARF row | Same line before | Same line after |
| --- | --- | --- | --- |
| `cowsay-debug.wasm`, calls | 712 | 455 | 712 |
| `cowsay-debug.wasm`, traps | 2,057 | 1,147 | 2,043 |
| CRuby, calls | 82,189 | 55,972 | 80,518 |
| CRuby, traps | 340,126 | 104,226 | 327,965 |

The CRuby Go file is 132.3 MB without the flag, 152.9 MB with it before, and 167.4 MB after.
The CRuby Java library grows from 141.7 MB to 163.3 MB with the flag.

### Answers to the questions of issue #103

1. The search stops at the function's first line.
   That is enough: it never takes another function's marker.
2. The tables above give the rates.
   A call site maps to its line, or to an inlined file's line.
3. On a C test program with three kinds of trap, each frame names the DWARF row of its instruction.
   Wasmtime's backtrace names the same lines, except one `unreachable` it puts one line higher.
4. The program prints the trace itself.
   A separate tool would need the generated file and the trace both, and a second command.

## Rejected alternatives

- **Perl's `#line N "file"` directive, as issue #103 proposed.**
  Perl counts the lines after the directive on from `N`, as Go does.
  A `die` three lines below a marker for line 10 reported line 13 (measured, Perl 5.44.0).
  Every line after the last directive, the runtime included, also takes that file's name.
  Go has `/*line*/` to restate a position in the line itself; Perl has no such form.
- **A `/*line*/` directive on every Go line after a marker.**
  It also restates the position on lines that close a block or branch, which no frame names.
  The CRuby Go file grew to 186.1 MB, 18.7 MB more than the lines that can panic or call.
- **The runtime and `main` above the functions in a Go file with markers.**
  It would also end the last marker's position.
  `//line :1` does that and keeps the layout of the output without the flag.
- **A JSR-45 source map in the Java class files.**
  It needs a tool that rewrites the class files after `javac`, a build step of its own.
- **A marker at the first operator of a statement.**
  It moved call sites to the line of their first argument.
  Exact call sites in `cowsay-debug.wasm` fell from 706 to 514.
- **Recording the frames in the trap unit itself.**
  It would change the output converted without the flag.
  The `__DIE__` handler and the Bash wrapper are installed only by a main that has markers.
- **The trace in library mode.**
  An embedder catches the trap with its own handler, which has the backtrace.

## Consequences

Positive: a trap in a converted C or Rust program names its source lines on six backends.
The marker placement also improves the positions of Go's `//line` directives.

Negative: Ruby, Python, Perl, Bash, and Java read their own file at a trap.
A moved or edited file maps wrongly, and Java prints no frame when it does not find `Main.java`.
A function the compiler inlined has no frame of its own.
A Go file with markers is 9.5% larger than before for CRuby.

Carry-over:

- Codon, Spinel, Emacs Lisp, and Vim9 script render markers as comments but print no trace.

Related decisions:

- [decision 38](38-dwarf-line-back-mapping.md) (the markers);
- [decision 11](11-bash-backend-lowering.md) (the Bash status chain);
- [decision 30](30-java-backend-lowering.md) (the Java splits);
- [decision 32](32-expression-folding.md) (expression folding);
- [decision 81](81-loop-body-extraction.md) (loop extraction);
- [decision 106](106-spinel-backend-signed-word-i64.md) (Spinel).
