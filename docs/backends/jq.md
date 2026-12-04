# jq backend

`--target jq`.
One jq program that runs in `jq -n`, or one jq module that another jq program imports.

## Output shape

A single `.jq` file.
jq values cannot change, so the whole state of the program is one array, the world.
Every function takes the world as its input and returns the new world as its output.
A library module defines these functions, which take and return the world:

| Name | What it is |
| --- | --- |
| `world` | A world without instances, the input of the first `instantiate`. |
| `instantiate(imports)` | Builds an instance; its handle is then in `.[1]`. |
| `invoke($h; $name; imports)` | Calls the exported function `$name` of instance `$h`. |
| `export_of($h; $name)` | Puts the export `$name` of instance `$h` in `.[1]`, or `null`. |
| `global_get($h; $name)` | Returns the value of an exported global. |
| `call(imports)` | Calls the function `.[4].ref`, an export's `ref`; the glue uses it to link modules. |

The arguments of a call are the array in `.[1]`, and so are its results after it.
`.[5]` belongs to the program that imports the module, and the world keeps it for that program.
Inside the module, the function at index 12 is `F12`.
The bundled runtime's functions start with `rt_`, such as `rt_trap`.

In **library** mode `--module-name` is required, and it names the file: `NAME.jq`.
It is one identifier matching `[A-Za-z_][A-Za-z0-9_]*`, which `import "NAME" as NAME;` takes as is.
Anything else is a conversion-time error.
In **standalone** mode the name is fixed, and `--module-name` is rejected.

| Value | jq value |
| --- | --- |
| i32 | a number in `0..=2**32 - 1` |
| i64 | `[HIGH, LOW]`, two numbers in `0..=2**32 - 1` |
| f32, f64 | a number; an f32 is a number re-rounded to single precision after each operation |
| `funcref` | `[HANDLE, INDEX]`, or `null` |

jq numbers are doubles, so an i64 is a pair of two i32 halves.
jq has no bitwise operator, so `and`, `or`, and `xor` read a table of bytes in the world.
The memory is an array of numbers, one for each 4 bytes, and an access outside it traps.

A local is a jq variable, bound again at each assignment.
jq has no jump, so a branch sets `.[0]`, and the code after it runs only while `.[0]` is 0.
A loop is a recursive definition with no parameters, which jq runs as a tail call.

## Requirements

jq **1.8 or newer**.
`mise install` installs the version `mise.toml` states.
Without `mise`, any jq 1.8 or newer on `PATH` works; `$DEWASM_JQ` names another one.

## Running it

```console
$ dewasm prog.wasm --target jq --mode standalone -o prog.jq
$ jq -n -R -s -j -f prog.jq --args -- arg1 arg2
```

`-R -s` makes `input` the whole standard input as one string, and `-j` writes the output as it is.
The program's arguments are the ones after `--args --`.
The exit status is the program's, through `halt_error`.
Standalone programs share one runtime interface: `argv`, `--dir` preopens, `--env` variables, exit/trap.
It is described in [`docs/standalone-interface.md`](../standalone-interface.md).

## Embedding a library artifact

```console
$ dewasm add.wasm --target jq --mode library --module-name add -o add.jq
```

```jq
import "add" as add;
def none: setpath([1]; null);
add::world | add::instantiate(none) | .[1] as $h
| setpath([1]; [2, 3]) | add::invoke($h; "add"; none) | .[1][0]   # 5
```

```console
$ jq -n -L . -f main.jq
5
```

The imports are a function of the world.
`instantiate` asks it for each import, with a request in `.[4]`:

| Request | Answer in `.[1]` |
| --- | --- |
| `{"op": "resolve", "module": M, "name": N}` | An export as `export_of` gives it, or `null`. |
| `{"op": "call", "ref": REF}` | The results of the call, for the arguments in `.[1]`. |

A function import is `{"kind": "func", "ref": REF}`; its `type` field, when present, is checked.
The module then calls it with the request `{"op": "call", "ref": REF}`.
A memory, a global, or a table import is an export of another instance in the same world.
So the two instances share it.

An import the function answers with `null` falls back to the bundled WASI, if it is a WASI function.
A trap is the error `{"wasm": "trap", "msg": MESSAGE, "world": WORLD}`.
`proc_exit` is the error `{"wasm": "exit", "code": CODE, "world": WORLD}`.
A missing import or one of the wrong kind is a link error.
It is the error `{"wasm": "link", "msg": MESSAGE, "world": WORLD}`.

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
  jq has no way to read the bits of a number, so the bit conversions compute them from the value.
  A NaN then reads back as the canonical one: its sign and payload are lost.
  `EXPECTED_FAILURES` in `tests/spec.rs` lists these cases as `nan-bits`.
- **Text only.**
  jq reads standard input as UTF-8 text and writes UTF-8 text.
  An invalid byte sequence reads as U+FFFD, both from standard input and in the output.
- **Standard output** is written when the program ends, and standard error at once.
- **Standard input** is read in full before the program starts.
  So an interactive program waits for its end.
- **Memory.**
  An instance has at most 4096 pages, 256 MiB, since jq keeps 8 bytes or more for every 4.
  A `memory.grow` past that returns -1.
- **Call depth.**
  A call checks a depth counter, and a guest recursion past it is the trap `call stack exhausted`.
  A frame with many variables counts as several, since each costs jq more memory.
- **Compile time.**
  jq compiles a program each time it runs, and that time grows with the program's size.
  `cowsay` compiles and runs in about 0.6 seconds.
  QuickJS-NG converts to 19 MB of jq, which takes about 80 seconds to compile.
