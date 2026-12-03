//! Emacs Lisp end-to-end suites: the shared library / WASI / apps case constants.
//! They come from `dewasm-test-helper` and run here against the Emacs Lisp backend.
//! This file holds ONLY these:
//!
//! - the [`BackendUnderTest`] implementation;
//! - named glue string constants;
//! - per-case macro calls.
//!
//! Which macros this file calls is the capability declaration.
//! A macro left uncalled carries a REASON comment.
//!
//! The built-in WASI has no file system: it is standard I/O, arguments, environment, and clocks.
//! So the `Fs` kind, the standalone `--dir` case, and the app cases that open a file are uncalled.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use dewasm_backend::{Backend, Mode, RuntimeLinkage};
use dewasm_backend_elisp::{find_emacs, ElispBackend};
use dewasm_test_helper::{BackendUnderTest, PtyCommand};

pub struct Elisp;

/// The options every run passes before the script: no user or site files, and no window.
const EMACS_ARGS: [&str; 3] = ["--batch", "-Q", "-l"];

impl BackendUnderTest for Elisp {
    fn name(&self) -> &'static str {
        "elisp"
    }

    fn backend(&self) -> &'static (dyn Backend + Sync) {
        &ElispBackend
    }

    fn interpreter(&self) -> PathBuf {
        find_emacs().expect("emacs >= 30 not found on PATH: see docs/testing.md")
    }

    /// A script runs as `emacs --batch -Q -l SCRIPT -- ARGS...`.
    /// The `--` keeps Emacs from reading `ARGS` as its own options, such as `-d`.
    /// The standalone main takes `ARGS` from `command-line-args-left` and ends in `kill-emacs`.
    /// So Emacs never reads an argument as a file to visit.
    fn run_bytes(&self, source: &str, args: &[&str], stdin: &[u8]) -> Output {
        let path = dewasm_test_helper::write_temp_script(source, "el");
        dewasm_test_helper::run_command_bytes(
            Command::new(self.interpreter())
                .args(EMACS_ARGS)
                .arg(&path)
                .arg("--")
                .args(args),
            stdin,
        )
    }

    fn pty_command(&self, source: &str, args: &[&str]) -> PtyCommand {
        let script = dewasm_test_helper::write_temp_script(source, "el");
        let mut argv: Vec<String> = EMACS_ARGS.iter().map(|a| a.to_string()).collect();
        argv.push(script.to_string_lossy().into_owned());
        argv.push("--".to_string());
        argv.extend(args.iter().map(|a| a.to_string()));
        PtyCommand {
            program: self.interpreter(),
            args: argv,
            cwd: None,
        }
    }

    /// Write each `.wat` module of a multi-module case into `dir` as its own `.el` file.
    /// Return the `load` forms that read them, with absolute paths.
    /// `shared_runtime` generates every module against one runtime, written to `rt.el`.
    /// Its prefix is `dewasm-rt-` (Alias linkage), so an imported table crosses modules.
    /// Otherwise each file is a library conversion that carries its own `NAME--rt-` runtime.
    fn compose_modules(
        &self,
        dir: &Path,
        modules: &[(&str, &str)],
        shared_runtime: bool,
    ) -> String {
        let write = |stem: &str, src: String| -> String {
            let path = dir.join(format!("{stem}.el"));
            std::fs::write(&path, src).unwrap();
            format!("(load \"{}\" nil t t)", path.display())
        };
        let mut loads = Vec::new();
        if shared_runtime {
            let mut units = BTreeSet::new();
            let mut sources = Vec::new();
            for (wat, name) in modules {
                let bytes = wat::parse_file(dewasm_test_helper::examples_dir().join(wat))
                    .expect("parse wat");
                let module = dewasm_core::build_module(&bytes).expect("build IR");
                let name = name.to_lowercase();
                let (src, u) = dewasm_backend_elisp::generate_with_units(
                    &module,
                    &name,
                    &RuntimeLinkage::Alias("dewasm-rt".to_string()),
                    false,
                )
                .expect("generate");
                units.extend(u);
                sources.push((name, src));
            }
            let rt =
                dewasm_backend_elisp::shared_runtime(&units, "dewasm-rt-").expect("bundle runtime");
            loads.push(write("rt", format!("{HEADER}{rt}")));
            for (stem, src) in sources {
                loads.push(write(&stem, format!("{HEADER}{src}")));
            }
        } else {
            for (wat, name) in modules {
                let name = name.to_lowercase();
                loads.push(write(
                    &name,
                    dewasm_test_helper::convert(
                        &ElispBackend,
                        &dewasm_test_helper::examples_dir().join(wat),
                        Mode::Library,
                        &name,
                    ),
                ));
            }
        }
        loads.join("\n")
    }

    fn run_in_dir(&self, dir: &Path, driver: &str) -> Output {
        let path = dir.join("driver.el");
        std::fs::write(&path, format!("{HEADER}{driver}")).unwrap();
        dewasm_test_helper::run_command(
            Command::new(self.interpreter())
                .args(EMACS_ARGS)
                .arg(&path)
                .current_dir(dir),
            "",
        )
    }
}

/// The first line of a file this suite writes: generated code needs lexical binding.
const HEADER: &str = ";;; -*- lexical-binding: t; coding: utf-8 -*-\n";

// ---------------------------------------------------------------------
// Library-case glue.

/// `add.wat`: call the exported functions and print each result.
const ELISP_ADD_GLUE: &str = r#"(add-instantiate)
(princ (format "%d\n" (add-invoke "add" 2 3)))
(princ (format "%d\n" (add-invoke "add" 4294967295 1)))
(princ (format "%d\n" (add-invoke "fib" 10)))
"#;

/// The `fd_write` interception the three WASI import cases share.
/// It writes the bytes of the first I/O vector and stores their count.
const ELISP_FD_WRITE: &str = r#"(defun my-fd-write (_fd iovs _iovs-len nwritten)
  (let* ((mem prog--mem)
         (ptr (prog--rt-load-i32 mem iovs))
         (len (prog--rt-load-i32 mem (+ iovs 4))))
    (send-string-to-terminal (substring mem ptr (+ ptr len)))
    (prog--rt-store-i32 mem nwritten len)
    0))
"#;

/// The override/fallback glue: an explicit `fd_write` import wins.
/// `random_get` falls back to the bundled WASI.
const ELISP_OVERRIDE_GLUE: &str = r#"(prog-instantiate
 (list (cons "wasi_snapshot_preview1" (list (cons "fd_write" #'my-fd-write)))))
(condition-case nil (prog-invoke "_start") (prog--rt-exit nil))
"#;

/// The `custom_wasi_provider` glue: a provider function covers both imports.
/// The bundled WASI binds an instance's memory only when an import falls back to it.
/// So `prog--rt-wasi-memory` staying `nil` is the observable that it was never used.
const ELISP_CUSTOM_PROVIDER_GLUE: &str = r#"(prog-instantiate
 (list (cons "wasi_snapshot_preview1"
             (lambda (name)
               (pcase name
                 ("fd_write" #'my-fd-write)
                 ("random_get" (lambda (&rest _) 0)))))))
(condition-case nil (prog-invoke "_start") (prog--rt-exit nil))
(princ (format "bundled wasi constructed: %s\n" (if prog--rt-wasi-memory "true" "false")))
"#;

/// The `partial_override_falls_back_to_bundled_wasi` glue: the override glue plus the same probe.
const ELISP_PARTIAL_OVERRIDE_GLUE: &str = r#"(prog-instantiate
 (list (cons "wasi_snapshot_preview1" (list (cons "fd_write" #'my-fd-write)))))
(condition-case nil (prog-invoke "_start") (prog--rt-exit nil))
(princ (format "bundled wasi constructed: %s\n" (if prog--rt-wasi-memory "true" "false")))
"#;

/// The `wasi_stdio_capture` glue: `prog--rt-wasi-output` takes every write of the guest.
/// The glue collects them in a string and prints it after the run.
const ELISP_STDIO_CAPTURE_GLUE: &str = r#"(defvar captured "")
(setq prog--rt-wasi-output (lambda (_fd data) (setq captured (concat captured data))))
(prog-instantiate)
(condition-case nil (prog-invoke "_start") (prog--rt-exit nil))
(setq prog--rt-wasi-output nil)
(send-string-to-terminal captured)
"#;

/// `SHARED_TABLE`'s driver: `shared_table_b.wat` imports the table under the module name `"a"`.
/// So the imports alist maps `"a"` to the exporter's export function.
const ELISP_SHARED_TABLE_GLUE: &str = r#"(tableexp-instantiate)
(tableimp-instantiate (list (cons "a" #'tableexp-export)))
(princ (format "%d\n" (tableimp-invoke "call0")))
"#;

/// Two library conversions loaded into one Emacs.
/// Each carries its own runtime under its own prefix.
/// So `alpha--rt-trap` and `beta--rt-trap` are two functions.
/// The trap that follows is Alpha's own error symbol.
const ELISP_EMBEDDED_COEXIST_GLUE: &str = r#"(alpha-instantiate)
(beta-instantiate)
(princ (format "%d\n" (alpha-invoke "div" 7 2)))
(princ (format "%d\n" (beta-invoke "div" 4294967289 2)))
(princ (if (and (fboundp 'alpha--rt-trap) (fboundp 'beta--rt-trap)
                (not (eq (symbol-function 'alpha--rt-trap) (symbol-function 'beta--rt-trap))))
           "distinct-rt\n"
         "same-rt\n"))
(condition-case nil (alpha-invoke "div" 1 0) (alpha--rt-trap (princ "trapped\n")))
"#;

/// The DOOM glue: the ten imports, the synthetic clock, and the P6 dump of the frame.
/// Pixels are B,G,R,A in memory, and the dump reorders them to R,G,B.
/// `{ticks}`/`{clock_step}` filled by the runner.
const ELISP_DOOM_FRAME_GLUE: &str = r#"(defvar doom-ms 0)
(defvar frame-off 0)
(defvar frame-w 0)
(defvar frame-h 0)
(doom-instantiate
 (list (cons "console" (list (cons "onErrorMessage" #'ignore)
                             (cons "onInfoMessage" #'ignore)))
       (cons "gameSaving" (list (cons "sizeOfSaveGame" (lambda (_id) 0))
                                (cons "readSaveGame" (lambda (_id _off) 0))
                                (cons "writeSaveGame" (lambda (_id _off _len) 0))))
       (cons "runtimeControl"
             (list (cons "timeInMilliseconds" (lambda () (setq doom-ms (+ doom-ms {clock_step}))))))
       (cons "ui" (list (cons "drawFrame" (lambda (off) (setq frame-off off) nil))))
       (cons "loading" (list (cons "onGameInit" (lambda (w h) (setq frame-w w frame-h h) nil))
                             (cons "wadSizes" #'ignore)
                             (cons "readWads" #'ignore)))))
(doom-invoke "initGame")
(dotimes (_ {ticks}) (doom-invoke "tickGame"))
(let* ((n (* frame-w frame-h))
       (out (make-string (* 3 n) 0)))
  (dotimes (i n)
    (let ((p (+ frame-off (* 4 i)))
          (q (* 3 i)))
      (aset out q (aref doom--mem (+ p 2)))
      (aset out (+ q 1) (aref doom--mem (+ p 1)))
      (aset out (+ q 2) (aref doom--mem p))))
  (send-string-to-terminal (format "P6\n%d %d\n255\n" frame-w frame-h))
  (send-string-to-terminal out))
"#;

/// The NES glue: load the example ROM into `allocRom`'s buffer.
/// Then tick `{frames}` times, and dump the frame.
/// Each screen byte indexes `agnes`'s 64-entry palette, R,G,B,A in memory.
/// `{rom}` and `{frames}` filled by the runner.
const ELISP_NES_FRAME_GLUE: &str = r#"(nes-instantiate)
(let* ((rom (with-temp-buffer
              (set-buffer-multibyte nil)
              (insert-file-contents-literally "{rom}")
              (buffer-string)))
       (ptr (nes-invoke "allocRom" (length rom))))
  (store-substring nes--mem ptr rom))
(unless (= (nes-invoke "initGame") 1)
  (error "initGame failed"))
(dotimes (_ {frames}) (nes-invoke "tickGame"))
(let* ((w (nes-invoke "frameWidth"))
       (h (nes-invoke "frameHeight"))
       (soff (nes-invoke "screenOffset"))
       (poff (nes-invoke "paletteOffset"))
       (n (* w h))
       (out (make-string (* 3 n) 0)))
  (dotimes (i n)
    (let ((c (+ poff (* 4 (logand (aref nes--mem (+ soff i)) 63))))
          (q (* 3 i)))
      (aset out q (aref nes--mem c))
      (aset out (+ q 1) (aref nes--mem (+ c 1)))
      (aset out (+ q 2) (aref nes--mem (+ c 2)))))
  (send-string-to-terminal (format "P6\n%d %d\n255\n" w h))
  (send-string-to-terminal out))
"#;

dewasm_test_helper::library_add_e2e!(Elisp, ELISP_ADD_GLUE);
dewasm_test_helper::wasi_import_override_e2e!(
    Elisp,
    &format!("{ELISP_FD_WRITE}{ELISP_OVERRIDE_GLUE}")
);
dewasm_test_helper::stdio_capture_e2e!(Elisp, ELISP_STDIO_CAPTURE_GLUE);
dewasm_test_helper::custom_wasi_provider_e2e!(
    Elisp,
    &format!("{ELISP_FD_WRITE}{ELISP_CUSTOM_PROVIDER_GLUE}")
);
dewasm_test_helper::partial_override_e2e!(
    Elisp,
    &format!("{ELISP_FD_WRITE}{ELISP_PARTIAL_OVERRIDE_GLUE}")
);

dewasm_test_helper::wasi_suite!(Elisp, Stdio);
dewasm_test_helper::wasi_suite!(Elisp, ArgsEnv);
// `wasi_suite!(Elisp, Poll)`: not called; the built-in WASI has no `poll_oneoff`.
// `wasi_suite!(Elisp, Fs, ...)`, `wasi_root_containment_e2e!`, and `standalone_dir_e2e!`:
// not called; the built-in WASI has no file system.
dewasm_test_helper::standalone_env_e2e!(Elisp);
// Byte-compiled functions call each other without the C stack.
// The call wrapper raises `max-lisp-eval-depth` above the 5000 guest frames.
dewasm_test_helper::deep_recursion_e2e!(Elisp);
dewasm_test_helper::folded_temp_reuse_e2e!(Elisp);
dewasm_test_helper::memory_operand_wrap_e2e!(Elisp);

dewasm_test_helper::cowsay_args_e2e!(Elisp);
dewasm_test_helper::cowsay_stdin_e2e!(Elisp);
dewasm_test_helper::gzip_e2e!(Elisp);
dewasm_test_helper::qjs_eval_e2e!(Elisp);
dewasm_test_helper::sqlite3_shell_e2e!(Elisp);
// The apps that open a file through WASI are not called, for the reason at `Fs` above.

dewasm_test_helper::doom_frame_e2e!(Elisp, ELISP_DOOM_FRAME_GLUE);
dewasm_test_helper::nes_frame_e2e!(Elisp, ELISP_NES_FRAME_GLUE);

dewasm_test_helper::shared_table_e2e!(Elisp, ELISP_SHARED_TABLE_GLUE);
dewasm_test_helper::embedded_coexist_e2e!(Elisp, ELISP_EMBEDDED_COEXIST_GLUE);
