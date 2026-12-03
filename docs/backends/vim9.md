# Vim9 script backend

`--target vim9`.
One Vim9 script that runs in `vim -es`, or that a running Vim imports.

## Output shape

A single `.vim` file that starts with `vim9script`.
Every name in it is local to the script, so several converted files can load into one Vim.
A script that imports the file reaches four exported functions:

| Name | What it is |
| --- | --- |
| `Instantiate` | Builds the instance, with an optional dictionary of imports. |
| `Invoke` | Calls an export by its name, with arguments, and returns its result. |
| `Export` | Returns an export: a function, a memory, a global, or a table. |
| `GlobalGet` | Returns the value of an exported global. |

Inside the file, the function at index 12 of the module is `F12`, and the memory is `mem`.
The bundled runtime's functions start with `Rt_`, such as `Rt_Trap`.

In **library** mode `--module-name` is required, and it names the file: `NAME.vim`.
It is one identifier matching `[A-Za-z_][A-Za-z0-9_]*`, which `import './NAME.vim'` takes as is.
Anything else is a conversion-time error.
In **standalone** mode the name is fixed, and `--module-name` is rejected.

| Value | Vim9 script value |
| --- | --- |
| i32 | a number in `0..=2**32 - 1` |
| i64 | a number, the signed 64-bit word with the same bits |
| f32, f64 | a float; an f32 is a float re-rounded to single precision after each operation |
| `funcref` | `[TYPE, FUNCTION]`, or `null` |

Vim numbers are signed 64-bit words that wrap, so an i64 is the word itself.
An unsigned i64 compare flips the sign bit of both sides first.
The memory is one blob, and an access outside it traps.

A block and a loop become `while true` with a branch register `br`.
A branch to the innermost loop is `continue`, and a branch past its end is `break`.
A branch out of nested loops sets `br`, and the code after it runs only while `br` is 0.
A `def` holds at most 10 nested loops.
So a loop nested 8 deep becomes a nested `def`, which counts its loops from 0 again.

## Requirements

Vim **9.2 or newer**, with the `+eval` feature that every normal build has.
`mise install` installs the version `mise.toml` states, from the `conda-forge` channel.
Without `mise`, any Vim 9.2 or newer on `PATH` works; `$DEWASM_VIM` names another one.

## Running it

```console
$ dewasm prog.wasm --target vim9 --mode standalone -o prog.vim
$ vim -N -u NONE -i NONE -n -X -es -S prog.vim -- arg1 arg2
```

`-es` runs Vim with no screen, and `-u NONE -i NONE` skip the user's settings.
The program's arguments are the ones after `--`.
The exit status is the program's, through `cquit`.
Standard output takes raw bytes, so the guest's output is not changed.
Standalone programs share one runtime interface: `argv`, `--dir` preopens, `--env` variables, exit/trap.
It is described in [`docs/standalone-interface.md`](../standalone-interface.md).

## Embedding a library artifact

```console
$ dewasm add.wasm --target vim9 --mode library --module-name add -o add.vim
```

```vim
vim9script
import './add.vim'
add.Instantiate({env: {log: (x) => writefile([string(x)], '/dev/stdout', 'a')}})
echo add.Invoke('add', 2, 3)   # 5
```

The imports are a dictionary from a module name to a provider.
A provider is a dictionary from a name to a value, or a function of the name that returns the value.
A function import is a function.
A global import is a list of one value, a memory is `{data: BLOB, max: PAGES}`, and a table is a list.
So two instances share one by passing the same list or dictionary.
`Export` returns that list or dictionary for the exporting side.

An import a provider leaves out falls back to the bundled WASI, if it is a WASI function.
A trap throws `wasm trap: MESSAGE`, and `proc_exit` throws `wasm exit: CODE`.
A missing import or one of the wrong kind throws `wasm link error: MESSAGE`.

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

- **NaN payloads.**
  Vim has no function that reads the bits of a float.
  So a NaN reads back as the canonical one: its sign and payload are lost.
  `EXPECTED_FAILURES` in `tests/spec.rs` lists these cases as `nan-bits`.
- **Standard input** is read in full on the first `fd_read`, so an interactive program waits for its end.
- **Call depth.**
  A call into the module raises `maxfuncdepth` to at least 100000.
  A guest recursion deeper than Vim's own stack allows is the trap `call stack exhausted`.
- **Speed.**
  Vim runs the script as its own byte code, with no JIT.
  The DOOM frame snapshot, the game's start and two ticks, takes about 2.5 seconds.
  `examples/doom/vim9` plays the game at about 1.7 ticks a second.
