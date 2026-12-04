# Real-world example apps

Prebuilt wasm binaries of real applications, for examples and end-to-end tests.
Each is fetched from its own upstream.

**No third-party artifact is committed to this repository.**
`./setup.sh` fetches files at fixed versions, verified by SHA-256, into `cache/`, which Git ignores.
Licensing of the binaries stays entirely with their upstream distribution.
`setup.sh` runs the per-app scripts in `scripts/`, with shared code in `scripts/common.sh`.
Run one directly to rebuild a single app after changing its version, for example `scripts/sqlite3.sh`.

## Running an app

`./run.sh <language> <app> [args...]` converts a cached app and runs it.
The converted program and its build go to `out/<language>-<app>/`, which Git ignores.

```console
$ ./setup.sh
$ ./run.sh ruby qjs -e 'console.log(6 * 7)'
42
$ ./run.sh python tree-sitter '{"list": [1, 2]}'
(document (object (pair key: (string (string_content)) value: (array (number) (number)))))
$ ./run.sh go perl 'printf "%s\n", join ",", map { $_ * $_ } 1..5'
1,4,9,16,25
```

A command app, such as `qjs`, is converted with `--mode standalone`.
Its arguments go to the program, and `--dir` and `--env` work as for any standalone program.
A library app, such as `tree-sitter`, is converted with `--mode library`.
`run.sh` then appends the driver `drivers/<app>.<extension>`, which calls the library's C API.
The driver takes its input from the arguments.
`./run.sh` without arguments lists the apps and the languages.

| Language | How `run.sh` runs the program |
| --- | --- |
| `ruby` | `ruby` |
| `python` | `python3` |
| `perl` | `perl` |
| `bash` | `bash`, or `$DEWASM_BASH` |
| `go` | `go build`; a library becomes a package that a `main` package calls |
| `java` | `javac`, then `java Main` |
| `codon` | `codon build` |
| `spinel` | `spinel`, which builds a native program |
| `elisp` | `emacs --batch` |
| `vim9` | `vim -es` |
| `awk` | `mawk -f`, or `$DEWASM_AWK` |
| `jq` | `jq -n -R -s -j -f`, or `$DEWASM_JQ` |

`run.sh` builds dewasm with `cargo run --release`; set `DEWASM` to the path of a binary to skip it.

## Tests

The `apps` cases convert each cached app and compare its output with Wasmtime's.
They live in `crates/dewasm-test-helper/src/apps.rs`.
`apps_capi.rs` and `apps_fs.rs` beside it hold the C-API and file system shapes.
The expected outputs come from Wasmtime, and `--features wasmtime_test` checks them again.
The C-API cases run the drivers in `drivers/` with the arguments that the case states.
Wasmtime cannot run a driver, so each of these cases states its expected output.
Each backend runs the cases as its `e2e` test.
For example, `cargo test -p dewasm-backend-ruby --test e2e apps` runs them for Ruby.
A missing cache or `ruby` fails the test loudly rather than skipping.
Run `./setup.sh` first.

## Apps

| App | Source | What it demonstrates |
| --- | --- | --- |
| `cowsay` | [dewasm/cowsay.wasm v0.4.1](https://github.com/dewasm/cowsay.wasm/releases/tag/v0.4.1), our own C reimplementation of `cowsay` 3.8.4 | arguments + `stdout`, the classic example; its debug build `cowsay-debug.wasm` carries the DWARF line table that the `--dwarf-line` tests read |
| `qjs` | [QuickJS-ng v0.18.0](https://github.com/quickjs-ng/quickjs/releases/tag/v0.18.0) `qjs-wasi.wasm` (official WASI CLI release asset) | a complete JavaScript engine (1.6 MB wasm) running on plain Ruby; deepened with file-I/O and REPL fixtures (Phase 5a) |
| `sqlite3` | [SQLite 3.54.1 amalgamation](https://sqlite.org/2026/sqlite-amalgamation-3540100.zip), built from source with `wasi-sdk` | the SQLite CLI shell |
| `minigzip` | [`zlib` 1.4](https://github.com/madler/zlib/releases/tag/v1.4), built from source with `wasi-sdk` | compression and decompression of binary data on stdio, the `gzip` stress test with identical output bytes that runs under **all five backends** (Phase 5b) |
| `rg` (`ripgrep`) | [`ripgrep` 16.0.0](https://github.com/BurntSushi/ripgrep/releases/tag/16.0.0), built with `cargo build --target wasm32-wasip1` | recursive directory search over a preopened fixture tree, byte-identical to `wasmtime --dir` (Ruby + Python + Go + Java, Phase 5b) |
| `ruby` (CRuby) | [ruby.wasm 2.10.1](https://github.com/ruby/ruby.wasm/releases/tag/2.10.1) full build (official prebuilt) | CRuby 3.4 executed on the Ruby backend, the "Ruby on Ruby" goal example (Ruby + Python, heavy; Phase 5b) |
| `pcap` (`libpcap`) | [`libpcap` 1.11.1](https://www.tcpdump.org/release/libpcap-1.11.1.tar.gz), built from source with `wasi-sdk` (reactor) | the BPF filter compiler of `libpcap` as a C-API library: `./run.sh <language> pcap 'tcp port 80'` prints the BPF program it compiles |
| `tree-sitter` | [tree-sitter 0.27.2](https://github.com/tree-sitter/tree-sitter/releases/tag/v0.27.2) + [`tree-sitter-json` 0.24.8](https://github.com/tree-sitter/tree-sitter-json/releases/tag/v0.24.8), built from source with `wasi-sdk` (reactor) | the tree-sitter parsing runtime as a C-API library: `./run.sh <language> tree-sitter <json>` prints the parse tree's S-expression |
| `perl` (`zeroperl`) | [`6over3/zeroperl`](https://github.com/6over3/zeroperl) (Perl 5.42), prebuilt wasm from the [`@6over3/zeroperl-ts`](https://www.npmjs.com/package/@6over3/zeroperl-ts) `npm` package | the Perl 5 interpreter (25 MB reactor) driven through its embedding C API: `./run.sh <language> perl <program>` runs a Perl program |
| `exiftool` | [`6over3/exiftool`](https://github.com/6over3/exiftool) `src/exiftool` (ExifTool 13.42, Phil Harvey's `Image::ExifTool` written only in Perl, flattened), the driver script only, into `cache/exiftool-lib/`; runs on the cached `zeroperl.wasm` | a real Perl app: the ExifTool CLI extracts EXIF tags from a committed image fixture through the converted Perl reactor, exercising the SFS-embedded module tree + preopened script/image: `./run.sh <language> exiftool <image> [options...]` |
| `toywasm` | [`toywasm` v76.0.0](https://github.com/yamt/toywasm/releases/tag/v76.0.0) `bin/toywasm` from the official `wasm32-wasi` release asset | a WebAssembly interpreter, itself compiled to wasm, converted to each backend and then interpreting a second cached wasm binary: `cowsay` run through the converted interpreter prints the same bytes as `cowsay` run directly (every backend) |
| `cpython-sdk` | [CPython 3.14.10](https://www.python.org/ftp/python/3.14.10/Python-3.14.10.tar.xz), built from source with `wasi-sdk` by its own `Tools/wasm/wasi` | the interpreter as a static library (`libpython3.14.a`), its headers, and its standard library, for a program that embeds CPython; the `pygments.rb` recipe of `examples/rails/dewasm_cext` links a reactor against it, which Wizer pre-initializes and dewasm converts |
| `mruby` | [`mruby` 4.1.0](https://github.com/mruby/mruby/archive/refs/tags/4.1.0.tar.gz) with its [Prism](https://github.com/ruby/prism) submodule, built from source with `wasi-sdk` and the `rake` of `mruby` | the `mruby` CLI, compiled with LLVM's SJLJ lowering so raise/rescue/ensure become wasm exception-handling instructions (`try_table`/`throw`); the exception-handling fixture: `mruby_eh_e2e!` runs raise, rescue, ensure, and retry through it on every backend but Bash |

Candidates need only the implemented WASI surface (see [`docs/support.md`](../../docs/support.md)).
With WASI file system support now landed for Ruby, that includes real file-backed I/O.
It is not limited to stdio, arguments, environment variables, clocks, and random numbers.
