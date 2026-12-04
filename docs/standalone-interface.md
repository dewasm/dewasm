# Standalone runtime interface

A program converted with `--mode standalone` is a self-contained CLI.
The generated `main` supplies the WASI guest its `argv`, environment, and file system preopens.
It also translates the guest's exit/trap into a process exit code.
That interface is uniform across every backend.
It is modelled on Wasmtime's CLI, so a converted program behaves like the `.wasm` it came from.

The guest runs as soon as the file is loaded.
No `__main__`-style guard stands between loading the artifact and running it.
A standalone artifact is therefore for executing, never for loading from other code.
An artifact to require, import, or source is what `--mode library` produces.

The artifact is self-contained, so its **internal** name is not part of any interface.
That name is therefore fixed:

- the module class is `Program` in Ruby, Python, and Java;
- Perl names it `package Program`;
- Go names it type `Program` in `package main`;
- the Bash function prefix is `program_`;
- the Emacs Lisp prefix is `program`;
- a Vim9 script has no such name, since every name in it is local to the script;
- the awk prefix is `main`;
- a jq program has no such name either: the definitions are in the program's own file.

`--module-name` is a library-mode flag and is rejected together with `--mode standalone`.

## Command line

```
<runner> <program> [--dir HOST::GUEST | --env NAME[=VAL]]... [--] [guest args...]
```

The generated `main` consumes a **leading run of `--dir` and `--env` flags**, in any order.
It hands everything after them to the guest as `argv[1..]`:

- `--dir HOST::GUEST` (repeatable) preopens host directory `HOST` at guest path `GUEST`.
  It behaves like `wasmtime run --dir`.
  Both `--dir X` and `--dir=X` are accepted.
  A value with no `::` mounts the same path on both sides (`--dir /data` = `--dir /data::/data`).
- `--env NAME=VAL` (repeatable) gives the guest the variable `NAME` with the value `VAL`.
  `--env NAME` gives it the value `NAME` has in the process, and nothing when it is unset.
  They behave like `wasmtime run --env`, and `--env=X` is accepted too.
  The guest's environment holds nothing else.
- `--` ends flag parsing; every following token is a guest argument.
  Use it to pass a guest a literal `--dir` or `--env`.
- The first token that is neither flag also ends parsing; it and the rest are guest arguments.

`<runner>` is the per-backend way to launch the program (below).
The flags are a shim parsed *inside the generated program*, not flags of the interpreter.
They therefore come after `<program>`, whereas `wasmtime` consumes its own before the `.wasm`.

### Per-backend runner lines

| Backend | Build | Run |
| --- | --- | --- |
| Ruby | — | `ruby prog.rb [flags...] [args...]` |
| Python | — | `python3 prog.py [flags...] [args...]` |
| Perl | — | `perl prog.pl [flags...] [args...]` |
| Bash | — | `bash prog.sh [flags...] [args...]` |
| Go | `go build -o prog prog.go` | `./prog [flags...] [args...]` |
| Java | `javac Main.java` | `java Main [flags...] [args...]` |
| Emacs Lisp | — | `emacs --batch -Q -l prog.el -- [flags...] [args...]` |
| Vim9 script | — | `vim -N -u NONE -i NONE -n -X -es -S prog.vim -- [flags...] [args...]` |
| awk | — | `mawk -f prog.awk -- [flags...] [args...]` |
| jq | — | `jq -n -R -s -j -f prog.jq --args -- [flags...] [args...]` |

## `argv`, environment, exit

| Aspect | Behavior |
| --- | --- |
| `argv[0]` | The program name: the name of the program file as run, without its directory (`prog.rb`, `prog`, `prog.sh`, ...), matching `basename(wasm)` under Wasmtime. **Java exception:** the JVM does not pass the launched file name to `main`, so Java uses the module class name, which in standalone mode is the fixed `Program`. **awk exception:** awk does not pass the name of its program file either, so awk uses the fixed prefix `main`. **jq exception:** jq gives a program no way to read its own file name, so it uses `main` too. |
| `argv[1..]` | The tokens left after flag parsing, in order. |
| Environment | Only the variables the `--env` flags name. A name given twice takes its last value, where Wasmtime gives the guest both entries. The order of the variables is not part of the interface. |
| `proc_exit(N)` | Process exits with code `N`. |
| `_start` returns | Process exits `0`. |
| trap | `trap: <message>` on `stderr`, process exits **134**. |
| `--dir` with no argument | `--dir requires a HOST::GUEST argument` on `stderr`, process exits **1**. |
| `--env` with no argument | `--env requires a NAME[=VAL] argument` on `stderr`, process exits **1**. |

## Trap trace

With `--dwarf-line` and a module that has DWARF line data, a program also prints where a trap was.
Ruby, Python, Perl, Bash, Go, and Java print one line per frame after the `trap:` line.
The innermost frame comes first.
A frame names its generated function and the source line of the nearest marker above it:

```console
$ dewasm prog.wasm --target ruby --mode standalone --dwarf-line --function-names -o prog.rb
$ ruby prog.rb
trap: integer divide by zero
    at _f10_divide (src/prog.c:7)
    at _f13_main (src/prog.c:28)
    at _f9__start (wasisdk://v34.0/src/wasi-libc/libc-bottom-half/crt/crt1-command.c:55)
```

The program reads its own file to find the markers, so the file must stay where it ran from.
Java looks for `Main.java` in the directory of its class files, or next to the source it ran.
Go needs no file: its `//line` directives give each frame its source position.
Go joins a relative source file name to the directory of the generated file.
A frame with no marker above it in its function is left out, such as a frame of the runtime.
A function the compiler inlined has no frame of its own, so its line shows in its caller's frame.
Codon, Spinel, Emacs Lisp, Vim9 script, awk, and jq print the `trap:` line alone.
Without `--dwarf-line`, every program prints the `trap:` line alone.

## Bash `--dir`

The Bash backend honors `--dir` with real WASI file system support.
It reaches the same exit/trap surface as the other backends through its status chain protocol.
That protocol uses status 133 for `proc_exit` and 134 for a trap.

## Examples

[`cat.wat`](../examples/wat/cat.wat) writes the files named by its arguments, or standard input with none.
It opens each file in the directory of the first `--dir`, and a file it cannot open makes it exit 1:

```console
$ dewasm examples/wat/cat.wat --target ruby --mode standalone -o cat.rb
$ mkdir notes
$ echo 'buy milk' > notes/todo.txt
$ ruby cat.rb --dir notes::/ /todo.txt
buy milk
$ ruby cat.rb --dir notes::/ /done.txt
cat: /done.txt: cannot open
$ echo $?
1
$ echo 'call mom' | ruby cat.rb
call mom
```

Under Wasmtime, `wasmtime run --dir notes::/ cat.wat /todo.txt` gives the same output.

[`printenv.wat`](../examples/wat/printenv.wat) writes its environment, one variable per line.
Given names, it writes their values, and exits 1 when one is not set:

```console
$ dewasm examples/wat/printenv.wat --target ruby --mode standalone -o printenv.rb
$ ruby printenv.rb
$ ruby printenv.rb --env GREETING=hello --env HOME
GREETING=hello
HOME=/home/user
$ ruby printenv.rb --env GREETING=hello HOME GREETING
hello
$ echo $?
1
```

The first run writes nothing, since the guest sees only the variables `--env` names.
`wasmtime run --env GREETING=hello --env HOME printenv.wat` writes the same two lines.
