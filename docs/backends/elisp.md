# Emacs Lisp backend

`--target elisp`.
One Emacs Lisp file that runs in `emacs --batch`, or loads into a running Emacs.

## Output shape

A single `.el` file with `lexical-binding`.
Every name it defines starts with its prefix, so several converted files can load into one Emacs.

| Name | What it is |
| --- | --- |
| `NAME-instantiate` | Builds the instance, with an optional alist of imports. |
| `NAME-invoke` | Calls an export by its name, with arguments, and returns its result. |
| `NAME-export` | Returns an export: a function, or the symbol of a variable. |
| `NAME-global-get` | Returns the value of an exported global. |
| `NAME--f12` | The function at index 12 of the module. |
| `NAME--mem` | The memory, a unibyte string. |
| `NAME--rt-trap` | A function of the bundled runtime, and so on for each runtime function. |

In **library** mode `--module-name` is required, and it is the prefix unchanged.
It is `-`-separated segments of `[A-Za-z0-9]`, starting with a letter, such as `sqlite3-shell`.
Anything else is a conversion-time error.
The file ends with `(provide 'NAME)`, so a file `NAME.el` on `load-path` loads with `require`.
In **standalone** mode the prefix is always `program` and `--module-name` is rejected.

The values follow the masked-unsigned convention of the other backends:

| Value | Emacs Lisp value |
| --- | --- |
| i32 | an integer in `0..=2**32 - 1` |
| i64 | an integer in `0..=2**64 - 1`, a bignum above the fixnum range |
| f32, f64 | a float; an f32 is a float re-rounded to single precision after each operation |
| `funcref` | `(TYPE . FUNCTION)`, or `nil` |

A block and a loop become one `while` form with a branch register `br`, not `catch` and `throw`.
A branch out of nested blocks sets `br`, and the code after it runs only while `br` is 0.

`NAME-instantiate` byte-compiles the module's functions the first time it runs.
Byte code calls byte code without the C stack, so a deep guest recursion runs.
To skip that step, byte-compile the file itself with `byte-compile-file`.

## Requirements

Emacs **30 or newer**.
`mise install` installs the version `mise.toml` states, from the `conda-forge` channel.
Without `mise`, any Emacs 30 or newer on `PATH` works; `$DEWASM_EMACS` names another one.

## Running it

```console
$ dewasm prog.wasm --target elisp --mode standalone -o prog.el
$ emacs --batch -Q -l prog.el -- arg1 arg2
```

The `--` keeps Emacs from reading the arguments as its own options.
The program drops one leading `--`, and the arguments after it are the program's.
Standalone programs share one runtime interface: `argv`, `--dir` preopens, `--env` variables, exit/trap.
It is described in [`docs/standalone-interface.md`](../standalone-interface.md).

## Embedding a library artifact

```console
$ dewasm add.wasm --target elisp --mode library --module-name add -o add.el
```

```elisp
(load "add.el")
(add-instantiate)
(add-invoke "add" 2 3)   ; => 5
```

The imports are an alist from a module name to a provider.
A provider is an alist from a name to a value, or a function of the name that returns the value.
A function import is a function.
A memory, global, or table import is the symbol of the variable that holds it.
So two instances can share one, and `NAME-export` returns that symbol for the exporting side.

```elisp
(add-instantiate
 (list (cons "env" (list (cons "log" (lambda (x) (message "%d" x)))))
       (cons "a" #'other-export)))
```

An import a provider leaves out falls back to the bundled WASI, if it is a WASI function.
A trap signals `NAME--rt-trap` with its message, and `proc_exit` signals `NAME--rt-exit` with the code.
The bundled WASI writes standard output with `send-string-to-terminal`.
Set `NAME--rt-wasi-output` to a function of a file descriptor and a unibyte string to take the output.

## Capabilities

Full wasm core 1.0, and the wasm 2.0 additions the core accepts.
Those are bulk memory and table operations, sign extension, saturating conversion, and multi-value.
Exception handling and tail calls are not lowered, and a module that uses them is rejected.
The official support table: [`docs/support.md`](../support.md).

The bundled WASI is a subset of WASI Preview 1, with no file system:

- arguments, environment, clocks, `random_get`, `sched_yield`, and `proc_exit`;
- `fd_write` to standard output and standard error, and `fd_read` from standard input;
- `fd_close`, `fd_seek`, `fd_fdstat_get`, and the preopen functions, which report no preopen.

Every other WASI function returns `ENOSYS`.
A standalone program reads `--dir` flags and drops them.

## Limits

- **Signaling NaNs.**
  Emacs sets the quiet bit of every NaN it builds, so a signaling NaN arrives as a quiet one.
  This includes a NaN that `f32.reinterpret_i32` or a load reads from memory.
  Every other NaN payload, the sign included, stays as the guest wrote it.
- **Standard input** is read in full on the first `fd_read`, so an interactive program waits for its end.
- **Speed.**
  The DOOM frame snapshot, the game's start and two ticks, takes about 5 seconds.
  The byte compile at instantiate is about 2 seconds of that.
