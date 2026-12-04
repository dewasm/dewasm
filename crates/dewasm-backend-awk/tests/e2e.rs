//! awk end-to-end suites: the shared library / WASI / apps case constants.
//! They come from `dewasm-test-helper` and run here against the awk backend.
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
//!
//! A library case appends its glue to the converted program, so the glue is part of that program.
//! The glue is a `BEGIN` block that calls the module's `NAME_` functions.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use dewasm_backend::{Backend, Mode};
use dewasm_backend_awk::{find_awk, AwkBackend};
use dewasm_test_helper::{BackendUnderTest, PtyCommand};

pub struct Awk;

impl BackendUnderTest for Awk {
    fn name(&self) -> &'static str {
        "awk"
    }

    fn backend(&self) -> &'static (dyn Backend + Sync) {
        &AwkBackend
    }

    fn interpreter(&self) -> PathBuf {
        find_awk().expect("mawk not found on PATH: see docs/testing.md")
    }

    /// A program runs as `awk -f PROGRAM -- ARGS...`.
    fn run_bytes(&self, source: &str, args: &[&str], stdin: &[u8]) -> Output {
        let path = dewasm_test_helper::write_temp_script(source, "awk");
        dewasm_test_helper::run_command_bytes(
            Command::new(self.interpreter())
                .arg("-f")
                .arg(&path)
                .arg("--")
                .args(args),
            stdin,
        )
    }

    fn pty_command(&self, source: &str, args: &[&str]) -> PtyCommand {
        let script = dewasm_test_helper::write_temp_script(source, "awk");
        let mut argv = vec!["-f".to_string(), script.to_string_lossy().into_owned()];
        argv.push("--".to_string());
        argv.extend(args.iter().map(|a| a.to_string()));
        PtyCommand {
            program: self.interpreter(),
            args: argv,
            cwd: None,
        }
    }

    /// Write each `.wat` module of a multi-module case into `dir` as a library program.
    /// awk reads several programs as one, from one `-f` option each, so there is no preamble.
    /// Every program carries its own runtime, so `shared_runtime` is not read.
    fn compose_modules(
        &self,
        dir: &Path,
        modules: &[(&str, &str)],
        _shared_runtime: bool,
    ) -> String {
        for (wat, name) in modules {
            let name = name.to_lowercase();
            let src = dewasm_test_helper::convert(
                &AwkBackend,
                &dewasm_test_helper::wat_fixtures_dir().join(wat),
                Mode::Library,
                &name,
            );
            std::fs::write(dir.join(format!("{name}.awk")), src).unwrap();
        }
        String::new()
    }

    /// Run `awk -f MODULE.awk ... -f driver.awk` in `dir`, the modules in name order.
    fn run_in_dir(&self, dir: &Path, driver: &str) -> Output {
        let mut modules: Vec<PathBuf> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().is_some_and(|e| e == "awk"))
            .collect();
        modules.sort();
        std::fs::write(dir.join("driver.awk"), driver).unwrap();
        let mut cmd = Command::new(self.interpreter());
        for m in &modules {
            cmd.arg("-f").arg(m);
        }
        cmd.arg("-f").arg("driver.awk").current_dir(dir);
        dewasm_test_helper::run_command(&mut cmd, "")
    }
}

// ---------------------------------------------------------------------
// Library-case glue.

/// `add.wat`: call the exported functions and print each result.
const AWK_ADD_GLUE: &str = r#"BEGIN {
  add_instantiate(imports)
  a[1] = 2; a[2] = 3; print add_invoke("add", a)
  a[1] = 4294967295; a[2] = 1; print add_invoke("add", a)
  split("", a); a[1] = 10; print add_invoke("fib", a)
}
"#;

/// The `fd_write` interception the three WASI import cases share.
/// It writes the bytes of the first I/O vector and stores their count.
/// `prog_import` is the hook every import the host provides calls.
const AWK_FD_WRITE: &str = r#"
function prog_import(module, name, args,  p, n, k) {
  if (name == "fd_write") {
    p = prog_load32(args[2])
    n = prog_load32(args[2] + 4)
    for (k = 0; k < n; k++) printf "%c", prog_load8(p + k)
    prog_store32(args[4], n)
  }
  return 0
}
"#;

/// The override/fallback glue: an explicit `fd_write` import wins.
/// `random_get` falls back to the bundled WASI.
const AWK_OVERRIDE_GLUE: &str = r#"BEGIN {
  imports["wasi_snapshot_preview1" SUBSEP "fd_write"] = 1
  if (prog_instantiate(imports)) prog_invoke("_start", args)
}
"#;

/// The `custom_wasi_provider` glue: the hook covers both imports.
/// `prog__wasi_on` is set only when an import falls back to the bundled WASI.
/// So its staying empty is the observable that the bundled WASI was never built.
const AWK_CUSTOM_PROVIDER_GLUE: &str = r#"BEGIN {
  imports["wasi_snapshot_preview1"] = 1
  if (prog_instantiate(imports)) prog_invoke("_start", args)
  print "bundled wasi constructed: " (prog__wasi_on ? "true" : "false")
}
"#;

/// The `partial_override_falls_back_to_bundled_wasi` glue: the override glue plus the same probe.
const AWK_PARTIAL_OVERRIDE_GLUE: &str = r#"BEGIN {
  imports["wasi_snapshot_preview1" SUBSEP "fd_write"] = 1
  if (prog_instantiate(imports)) prog_invoke("_start", args)
  print "bundled wasi constructed: " (prog__wasi_on ? "true" : "false")
}
"#;

/// The `wasi_stdio_capture` glue: with `prog_capture` set, `prog_output` takes each byte written.
/// The glue prints the bytes after the run.
/// A program whose module imports a function defines the hook, which here provides nothing.
const AWK_STDIO_CAPTURE_GLUE: &str = r#"function prog_import(module, name, args) {
  return 0
}

BEGIN {
  prog_capture = 1
  if (prog_instantiate(imports)) prog_invoke("_start", args)
  prog_capture = 0
  for (k = 0; k < prog_noutput; k++) printf "%c", prog_output[k]
}
"#;

/// Two library conversions read as one program.
/// awk refuses a program that defines a function twice, so the program running at all is the proof.
/// Each runtime also fills its own power table, which the glue reads.
/// The trap that follows is Alpha's own.
const AWK_EMBEDDED_COEXIST_GLUE: &str = r#"BEGIN {
  alpha_instantiate(imports)
  beta_instantiate(imports)
  a[1] = 7; a[2] = 2; print alpha_invoke("div", a)
  a[1] = 4294967289; a[2] = 2; print beta_invoke("div", a)
  print (alpha__P[8] == 256 && beta__P[8] == 256 ? "distinct-rt" : "same-rt")
  a[1] = 1; a[2] = 0; alpha_invoke("div", a)
  if (DEWASM_TRAP == 1) print "trapped"
}
"#;

/// The DOOM glue: the hook for the ten imports, the synthetic clock, and the P6 dump of the frame.
/// The clock's i64 goes back as its decimal string.
/// Pixels are B,G,R,A in memory, and the dump reorders them to R,G,B.
/// `%c` of a number writes that byte under mawk, the interpreter of the suite.
/// `{ticks}`/`{clock_step}` filled by the runner.
const AWK_DOOM_FRAME_GLUE: &str = r#"function doom_import(module, name, args) {
  if (name == "timeInMilliseconds") {
    doom_ms += {clock_step}
    return doom_ms
  }
  if (name == "drawFrame") frame_off = args[1]
  if (name == "onGameInit") {
    frame_w = args[1]
    frame_h = args[2]
  }
  return 0
}

BEGIN {
  split("console gameSaving runtimeControl ui loading", modules, " ")
  for (k in modules) imports[modules[k]] = 1
  if (!doom_instantiate(imports)) exit 1
  doom_invoke("initGame", args)
  for (t = 0; t < {ticks}; t++) doom_invoke("tickGame", args)
  if (DEWASM_TRAP) {
    print "trap: " DEWASM_MSG > "/dev/stderr"
    exit 1
  }
  printf "P6\n%d %d\n255\n", frame_w, frame_h
  n = frame_w * frame_h
  for (i = 0; i < n; i++) {
    p = frame_off + 4 * i
    printf "%c%c%c", doom_load8(p + 2), doom_load8(p + 1), doom_load8(p)
  }
}
"#;

dewasm_test_helper::library_add_e2e!(Awk, AWK_ADD_GLUE);
dewasm_test_helper::wasi_import_override_e2e!(Awk, &format!("{AWK_FD_WRITE}{AWK_OVERRIDE_GLUE}"));
dewasm_test_helper::stdio_capture_e2e!(Awk, AWK_STDIO_CAPTURE_GLUE);
dewasm_test_helper::custom_wasi_provider_e2e!(
    Awk,
    &format!("{AWK_FD_WRITE}{AWK_CUSTOM_PROVIDER_GLUE}")
);
dewasm_test_helper::partial_override_e2e!(
    Awk,
    &format!("{AWK_FD_WRITE}{AWK_PARTIAL_OVERRIDE_GLUE}")
);

dewasm_test_helper::wasi_suite!(Awk, Stdio);
dewasm_test_helper::wasi_suite!(Awk, ArgsEnv);
dewasm_test_helper::wasi_suite!(Awk, ClockRandom);
// `wasi_suite!(Awk, Poll)`: not called; the bundled WASI has no `poll_oneoff`.
// `wasi_suite!(Awk, Fs, ...)`, `wasi_root_containment_e2e!`, and `standalone_dir_e2e!`:
// not called; the bundled WASI has no file system.
dewasm_test_helper::standalone_env_e2e!(Awk);
dewasm_test_helper::printenv_example_e2e!(Awk);
// mawk keeps a function's frame on its own evaluation stack, which grows on the heap.
// It runs the 5000 guest frames without a change to the entrypoint.
dewasm_test_helper::deep_recursion_e2e!(Awk);
dewasm_test_helper::folded_temp_reuse_e2e!(Awk);
dewasm_test_helper::memory_operand_wrap_e2e!(Awk);

dewasm_test_helper::cowsay_args_e2e!(Awk);
dewasm_test_helper::cowsay_stdin_e2e!(Awk);
dewasm_test_helper::gzip_e2e!(Awk);
dewasm_test_helper::qjs_eval_e2e!(Awk);
dewasm_test_helper::sqlite3_shell_e2e!(Awk);
// `ultra`: mawk took 112 s for the 189 MB program, most of it to read the program.
dewasm_test_helper::cruby_packed_hello_e2e!(Awk, ultra);
// `mruby_eh_e2e!`: not called; the backend has no lowering of exception handling.
// The C-API cases (`pcap_compile_e2e!` and the others) are not called.
// Each needs a driver under `examples/apps/drivers/`, and awk has none yet.
// The apps that open a file through WASI are not called, for the reason at `Fs` above.
// `qjs_repl_pty_e2e!`: not called; the bundled `fd_read` reads all of standard input at once.
// So an interactive program gets no input before the terminal closes.

dewasm_test_helper::doom_frame_e2e!(Awk, AWK_DOOM_FRAME_GLUE);

// `shared_table_e2e!`: not called; an awk array has no reference two modules could share.
// So the backend rejects an imported table at conversion time.
dewasm_test_helper::embedded_coexist_e2e!(Awk, AWK_EMBEDDED_COEXIST_GLUE);
