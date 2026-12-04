//! jq end-to-end suites: the shared library / WASI / apps case constants.
//! They come from `dewasm-test-helper` and run here against the jq backend.
//! This file holds ONLY these:
//!
//! - the [`BackendUnderTest`] implementation;
//! - named glue string constants;
//! - per-case macro calls.
//!
//! Which macros this file calls is the capability declaration.
//! A macro left uncalled carries a REASON comment.
//!
//! The bundled WASI has no file system: it is standard I/O, arguments, environment, and clocks.
//! So the `Fs` kind, the standalone `--dir` case, and the app cases that open a file are uncalled.
//! jq writes text only, in UTF-8, so no case whose output is binary can run either.
//!
//! A library case appends its glue to the converted module, so the glue is part of that program.
//! It reaches `world`, `instantiate`, `invoke`, and `export_of` by their names.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use dewasm_backend::{Backend, Mode};
use dewasm_backend_jq::{find_jq, JqBackend, JQ_ARGS};
use dewasm_test_helper::BackendUnderTest;

pub struct Jq;

impl BackendUnderTest for Jq {
    fn name(&self) -> &'static str {
        "jq"
    }

    fn backend(&self) -> &'static (dyn Backend + Sync) {
        &JqBackend
    }

    fn interpreter(&self) -> PathBuf {
        find_jq().expect("jq >= 1.8 not found on PATH: see docs/testing.md")
    }

    /// A program runs as `jq -n -R -s -j -f PROGRAM --args -- ARGS...`.
    fn run_bytes(&self, source: &str, args: &[&str], stdin: &[u8]) -> Output {
        let path = dewasm_test_helper::write_temp_script(source, "jq");
        dewasm_test_helper::run_command_bytes(
            Command::new(self.interpreter())
                .args(JQ_ARGS)
                .arg("-f")
                .arg(&path)
                .arg("--args")
                .arg("--")
                .args(args),
            stdin,
        )
    }

    /// Write each `.wat` module of a multi-module case into `dir` as a library module.
    /// Return the `import` lines that bind them.
    /// Every module carries its own runtime, so `shared_runtime` is not read.
    fn compose_modules(
        &self,
        dir: &Path,
        modules: &[(&str, &str)],
        _shared_runtime: bool,
    ) -> String {
        let mut imports = Vec::new();
        for (wat, name) in modules {
            let name = name.to_lowercase();
            let path = dir.join(format!("{name}.jq"));
            let src = dewasm_test_helper::convert(
                &JqBackend,
                &dewasm_test_helper::wat_fixtures_dir().join(wat),
                Mode::Library,
                &name,
            );
            std::fs::write(&path, src).unwrap();
            imports.push(format!("import \"{name}\" as {name};"));
        }
        imports.join("\n")
    }

    /// The driver finds the modules through `-L`, which `modulemeta` reads as well.
    fn run_in_dir(&self, dir: &Path, driver: &str) -> Output {
        let path = dir.join("driver.jq");
        std::fs::write(&path, driver).unwrap();
        dewasm_test_helper::run_command(
            Command::new(self.interpreter())
                .args(JQ_ARGS)
                .arg("-L")
                .arg(dir)
                .arg("-f")
                .arg(&path)
                .current_dir(dir),
            "",
        )
    }
}

// ---------------------------------------------------------------------
// Library-case glue.

/// The answer to every request: no import is given, so WASI falls back to the bundled one.
const NONE: &str = r#"
def none: setpath([1]; null);
"#;

/// `add.wat`: call the exported functions and print each result.
const JQ_ADD_GLUE: &str = r#"
world | instantiate(none) | .[1] as $h
| (setpath([1]; [2, 3]) | invoke($h; "add"; none) | "\(.[1][0])\n"),
  (setpath([1]; [4294967295, 1]) | invoke($h; "add"; none) | "\(.[1][0])\n"),
  (setpath([1]; [10]) | invoke($h; "fib"; none) | "\(.[1][0])\n")
"#;

/// The `fd_write` interception the three WASI import cases share.
/// It keeps the bytes of the first I/O vector in `.[5].out` and stores their count.
/// The memory is an array of 32-bit words, least significant byte first.
const JQ_FD_WRITE: &str = r#"
def byte($m; $a): (.[$m][$a / 4 | floor] / pow(2; 8 * ($a % 4)) | floor) % 256;

def my_fd_write:
  .[1] as [$fd, $iovs, $cnt, $nwritten]
  | .[5].mem as $m
  | .[$m][$iovs / 4] as $p
  | .[$m][$iovs / 4 + 1] as $n
  | setpath([5, "out"]; .[5].out + [range($p; $p + $n) as $a | byte($m; $a)])
  | setpath([$m, $nwritten / 4]; $n)
  | setpath([1]; [0]);

def fd_write_func: {"kind": "func", "type": "i32,i32,i32,i32->i32", "ref": "fd_write"};

# Instantiate, run `_start` to its exit, and leave the bytes written in `.[5].out`.
def run(imports):
  instantiate(imports) | .[1] as $h
  | (export_of($h; "memory") | .[1].slot) as $m
  | setpath([5]; {"mem": $m, "out": []})
  | setpath([1]; [])
  | try invoke($h; "_start"; imports)
    catch (if type == "object" and .wasm == "exit" then .world else error end);

def constructed: "bundled wasi constructed: \(.[3] | length > 0)\n";
"#;

/// The override/fallback glue: an explicit `fd_write` import wins.
/// `random_get` falls back to the bundled WASI.
const JQ_OVERRIDE_GLUE: &str = r#"
def glue:
  .[4] as $q
  | if $q.op == "resolve" then
      setpath([1]; if $q.name == "fd_write" then fd_write_func else null end)
    else my_fd_write
    end;
world | run(glue) | .[5].out | implode
"#;

/// The `custom_wasi_provider` glue: the glue covers both imports.
/// The bundled WASI keeps its state in `.[3]`, so `.[3]` staying empty shows it was never used.
const JQ_CUSTOM_PROVIDER_GLUE: &str = r#"
def glue:
  .[4] as $q
  | if $q.op == "resolve" then
      setpath([1];
        if $q.name == "fd_write" then fd_write_func
        elif $q.name == "random_get" then {"kind": "func", "ref": "random_get"}
        else null end)
    elif $q.ref == "fd_write" then my_fd_write
    else setpath([1]; [0])
    end;
world | run(glue) | (.[5].out | implode), constructed
"#;

/// The `partial_override_falls_back_to_bundled_wasi` glue: the override glue plus the same probe.
const JQ_PARTIAL_OVERRIDE_GLUE: &str = r#"
def glue:
  .[4] as $q
  | if $q.op == "resolve" then
      setpath([1]; if $q.name == "fd_write" then fd_write_func else null end)
    else my_fd_write
    end;
world | run(glue) | (.[5].out | implode), constructed
"#;

/// The `wasi_stdio_capture` glue: the bundled WASI keeps every write to standard output.
/// They are the chunks of bytes in `.[3].out`, which the glue prints after the run.
const JQ_STDIO_CAPTURE_GLUE: &str = r#"
world | instantiate(none) | .[1] as $h
| setpath([1]; [])
| (try invoke($h; "_start"; none)
   catch (if type == "object" and .wasm == "exit" then .world else error end))
| [.[3].out[][]] | implode
"#;

/// `SHARED_TABLE`'s driver: `shared_table_b.wat` imports the table under the module name `"a"`.
/// A call through the table reaches the exporter through the glue, which knows each module.
const JQ_SHARED_TABLE_GLUE: &str = r#"
def glue:
  .[4] as $q
  | if $q.op == "resolve" then
      if $q.module == "a" then tableexp::export_of(.[5].exp; $q.name) else setpath([1]; null) end
    elif .[$q.ref[0]].code == "tableexp" then tableexp::call(glue)
    else tableimp::call(glue)
    end;
tableexp::world | tableexp::instantiate(glue) | setpath([5]; {"exp": .[1]})
| tableimp::instantiate(glue) | .[1] as $h
| setpath([1]; []) | tableimp::invoke($h; "call0"; glue) | "\(.[1][0])\n"
"#;

/// Two library conversions imported into one program.
/// Each module defines its own runtime, so each holds a function `rt_trap` of its own.
/// `modulemeta` lists the functions a module defines.
/// The trap that follows is Alpha's own error.
const JQ_EMBEDDED_COEXIST_GLUE: &str = r#"
def none: setpath([1]; null);
alpha::world | alpha::instantiate(none) | .[1] as $a | beta::instantiate(none) | .[1] as $b
| (setpath([1]; [7, 2]) | alpha::invoke($a; "div"; none) | "\(.[1][0])\n"),
  (setpath([1]; [4294967289, 2]) | beta::invoke($b; "div"; none) | "\(.[1][0])\n"),
  (if ["alpha", "beta"] | all(modulemeta.defs | index("rt_trap/1") != null)
   then "distinct-rt\n" else "same-rt\n" end),
  (try (setpath([1]; [1, 0]) | alpha::invoke($a; "div"; none) | "no trap\n")
   catch (if type == "object" and .wasm == "trap" then "trapped\n" else error end))
"#;

dewasm_test_helper::library_add_e2e!(Jq, &format!("{NONE}{JQ_ADD_GLUE}"));
dewasm_test_helper::wasi_import_override_e2e!(Jq, &format!("{JQ_FD_WRITE}{JQ_OVERRIDE_GLUE}"));
dewasm_test_helper::stdio_capture_e2e!(Jq, &format!("{NONE}{JQ_STDIO_CAPTURE_GLUE}"));
dewasm_test_helper::custom_wasi_provider_e2e!(
    Jq,
    &format!("{JQ_FD_WRITE}{JQ_CUSTOM_PROVIDER_GLUE}")
);
dewasm_test_helper::partial_override_e2e!(Jq, &format!("{JQ_FD_WRITE}{JQ_PARTIAL_OVERRIDE_GLUE}"));

dewasm_test_helper::wasi_suite!(Jq, Stdio);
dewasm_test_helper::wasi_suite!(Jq, ArgsEnv);
// `wasi_suite!(Jq, Poll)`: not called; the bundled WASI has no `poll_oneoff`.
// `wasi_suite!(Jq, Fs, ...)`: not called; the bundled WASI has no file system.
// `wasi_root_containment_e2e!`, `standalone_dir_e2e!`, `cat_example_e2e!`: the same.
dewasm_test_helper::standalone_env_e2e!(Jq);
dewasm_test_helper::printenv_example_e2e!(Jq);
// jq keeps its frames on the heap, so 5000 guest frames need no fix.
dewasm_test_helper::deep_recursion_e2e!(Jq);
dewasm_test_helper::folded_temp_reuse_e2e!(Jq);
dewasm_test_helper::memory_operand_wrap_e2e!(Jq);

dewasm_test_helper::cowsay_args_e2e!(Jq);
dewasm_test_helper::cowsay_stdin_e2e!(Jq);
// `gzip_e2e!`: not called; its input and output are binary.
// jq reads standard input as UTF-8 text and writes UTF-8 text only.
dewasm_test_helper::qjs_eval_e2e!(Jq, ultra);
dewasm_test_helper::sqlite3_shell_e2e!(Jq, ultra);
// `qjs_repl_pty_e2e!`: not called; jq reads all of standard input before the program starts.
// The apps that open a file are not called, for the reason at `Fs` above.
// `mruby_eh_e2e!`: not called; the backend declares no exception handling.
// `doom_frame_e2e!`: not called; the frame is binary output.

dewasm_test_helper::shared_table_e2e!(Jq, JQ_SHARED_TABLE_GLUE);
dewasm_test_helper::embedded_coexist_e2e!(Jq, JQ_EMBEDDED_COEXIST_GLUE);
