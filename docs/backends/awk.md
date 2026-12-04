# awk backend

`--target awk`.
One POSIX awk program that runs on mawk, gawk, and the One True Awk (nawk).

## Output shape

A single `.awk` file of functions and, in standalone mode, one `BEGIN` block.
awk has one namespace for every function and global, so each name starts with the module name.
A program that reads the file with `-f NAME.awk` calls these:

| Name | What it is |
| --- | --- |
| `NAME_instantiate(imports)` | Builds the instance and returns 1; on a trap or a link error it returns 0. |
| `NAME_invoke(name, args)` | Calls an export by its name with the arguments `args[1]`, `args[2]`, ... and returns its first result. |
| `NAME_results` | The array of every result of the last call, from index 1. |
| `NAME_global(name)` | Returns the value of an exported global. |
| `NAME_load8`, `NAME_load32` | Read a byte or a 32-bit word of the memory. |
| `NAME_store8`, `NAME_store32` | Write a byte or a 32-bit word of the memory. |

Inside the file, the function at index 12 of the module is `NAME__f12`.
The bundled runtime's functions start with `NAME__`, such as `NAME__Trap`.

In **library** mode `--module-name` is required, and it is that prefix.
It is one identifier matching `[A-Za-z][A-Za-z0-9_]*`, used unchanged.
Anything else is a conversion-time error.
In **standalone** mode the prefix is fixed as `main`, and `--module-name` is rejected.

| Value | awk value |
| --- | --- |
| i32 | a number in `0..=2**32 - 1` |
| i64 | two such numbers, the low and the high word; at the interface, a decimal string of the unsigned value |
| f32, f64 | a number; an f32 is a number re-rounded to single precision after each operation |
| `funcref` | the function index plus 1, or 0 for null |

An awk number is a double, so it holds an i32 exactly but not an i64.
The memory is an array of 32-bit words, and an access outside it traps.
A function's locals are extra parameters, which is how awk makes a variable local.

A block and a loop become `while (1)` with a branch register `br`.
A branch to the innermost loop is `continue`, and a branch past its end is `break`.
A branch out of nested loops sets `br`, and the code after it runs only while `br` is 0.

## Requirements

One of these, at the version `mise.toml` states or a POSIX one of another version:

| Interpreter | Installed by `mise install` as | Notes |
| --- | --- | --- |
| mawk | `mawk`, built from source | The fastest of the three; the tests use it. |
| gawk | `gawk`, from the `conda-forge` channel | Passes the specification harness too. |
| the One True Awk | `nawk`, built from source with `bison` | See the limits below. |

`$DEWASM_AWK` names the interpreter the tests use in place of `mawk`.

## Running it

```console
$ dewasm prog.wasm --target awk --mode standalone -o prog.awk
$ mawk -f prog.awk -- arg1 arg2
```

The program's arguments are the ones after `--`.
The exit status is the program's.
Standard output takes raw bytes, so the guest's output is not changed.
Standalone programs share one runtime interface: `argv`, `--dir` preopens, `--env` variables, exit/trap.
It is described in [`docs/standalone-interface.md`](../standalone-interface.md).

## Embedding a library artifact

```console
$ dewasm add.wasm --target awk --mode library --module-name add -o add.awk
```

```awk
BEGIN {
  add_instantiate(imports)
  args[1] = 2; args[2] = 3
  print add_invoke("add", args)   # 5
}
```

```console
$ mawk -f add.awk -f main.awk
```

A module that imports a function calls `NAME_import(module, name, args)`, which the host defines.
The host marks each import it provides in `imports`: `imports[module, name] = 1` or `imports[module] = 1`.
The hook takes the arguments in `args[1]`, `args[2]`, ... and returns the first result.
An i64 is a decimal string there, as it is for `NAME_invoke`.
It puts further results in `NAME_results[2]`, `NAME_results[3]`, ...
awk reads no program that calls a function it does not define.
So a host of such a module defines the hook even when it provides nothing.

An import the host does not mark falls back to the bundled WASI, if it is a WASI function.
Any other import it does not mark is a link error.
A trap sets `DEWASM_TRAP` to 1 and `DEWASM_MSG` to its message, and `proc_exit` sets it to 2.
`DEWASM_EXIT` is then the exit code.
`NAME_capture = 1` sends the guest's writes to standard output and standard error to `NAME_output`.
That array holds one byte a value, from index 0, and `NAME_noutput` counts them.

Several artifacts can be read into one program.
Each defines names of its own prefix, so they do not collide.
A memory, a table, or a global is not shared between them, so the backend rejects such imports.

## Capabilities

Wasm core 1.0 but imported memories, tables, and globals, which are rejected.
The wasm 2.0 additions the core accepts are supported too.
Those are bulk memory and table operations, sign extension, saturating conversion, and multi-value.
Exception handling and tail calls are not lowered, and a module that uses them is rejected.
The official support table: [`docs/support.md`](../support.md).

The bundled WASI is a subset of WASI Preview 1, with no file system:

- arguments, environment, clocks, `random_get`, `sched_yield`, and `proc_exit`;
- `fd_write` to standard output and standard error, and `fd_read` from standard input;
- `fd_close`, `fd_seek`, `fd_fdstat_get`, and the preopen functions, which report no preopen.

Every other WASI function returns `ENOSYS`.
A standalone program reads `--dir` flags and drops them.
The clocks run `date +%s`, so their resolution is one second.
`random_get` uses awk's `rand`, which is not a cryptographic source.

## Limits

- **NaN payloads.**
  awk has no function that reads the bits of a number.
  So a NaN reads back as the canonical one: its sign and payload are lost.
  `EXPECTED_FAILURES` in `tests/spec.rs` lists these cases as `nan-bits`.
- **Standard input** is read in full on the first `fd_read`, so an interactive program waits for its end.
- **Call depth.**
  A guest recursion 20000 calls deep is the trap `call stack exhausted`.
  mawk and gawk run that depth.
  The One True Awk runs it with a C stack of 64 MB (`ulimit -s 65520`), and 5000 calls with 8 MB.
- **The One True Awk.**
  It turns -0 into +0 in every assignment, so a negative zero result reads as a positive one.
  It stops a call of more than 50 arguments and locals, and a call passes each parameter.
  So a function keeps its least used locals in a local array past that count.
  Each parameter counts twice there.
  Under mawk, QuickJS ran as fast with that limit as without it.
  A function of more than 24 parameter words cannot be called at all.
- **Speed.**
  mawk runs the program as its own byte code, with no JIT.
  The DOOM frame snapshot, the game's start and two ticks, takes about 3.6 seconds under mawk.
