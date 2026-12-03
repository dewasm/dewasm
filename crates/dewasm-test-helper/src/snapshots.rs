//! The execution-snapshot registry.
//! It holds one entry per checked-in snapshot the WASI runner can regenerate.
//! So `cargo xtask update-snapshots` regenerates every one from a single table.
//! No snapshot needs a per-case manual capture.
//!
//! Each [`WasmtimeSnapshot`] pairs a snapshot's write path with a capture closure.
//! The closure reruns the case under the `engine` given to [`wasmtime_snapshots`].
//! It returns the bytes to write.
//! The DOOM frame is deliberately **not** here.
//! It drives a custom-import interface through the `wasmtime` crate directly (issue #114).
//! This test-only helper crate must not depend on that crate.
//! So `xtask` appends that target itself.
//!
//! The compare-only `apps`/`gzip`/`fs_apps` suites never touch this module.
//! Capture stays a separate, explicit code path, with no environment-variable "update mode".
//! That keeps the freshness comparison honest (`docs/testing.md`).

use std::path::PathBuf;

use crate::apps::{
    capture_app_stdout, capture_gzip_compress, COWSAY_ARGS, COWSAY_STDIN, QJS_EVAL, SQLITE3_SHELL,
};
use crate::apps_fs::{capture_fs_app_stdout, QJS_FILE_IO, RG_SEARCH, SQLITE3_SHELL_DBFILE};
use crate::backend::BackendUnderTest;
use crate::fixtures::apps_snapshot_dir;
use crate::qjs_repl::{capture_qjs_repl_transcript, qjs_repl_snapshot_path};

/// One execution snapshot that can be regenerated.
/// Its `label` is a path relative to the repository root.
/// The optional substring filter and the printed line use it.
/// Its absolute `path` is where to write.
/// Its `capture` closure reruns the case and returns the bytes.
/// `capture` fails loud on a missing cache or a missing runner.
/// The underlying runners carry the exact set-up message.
pub struct WasmtimeSnapshot {
    pub label: String,
    pub path: PathBuf,
    pub capture: Box<dyn Fn() -> Vec<u8>>,
}

/// Every execution snapshot the WASI runner can regenerate.
/// Those are the nine targets excluding DOOM.
/// Each maps to its snapshot file by the `<case>.stdout`/`.gz`/`.transcript` convention.
/// `xtask` loops over these (plus the DOOM frame) for `update-snapshots`.
/// It passes the Wasmtime `engine` that runs each case.
pub fn wasmtime_snapshots(engine: &'static dyn BackendUnderTest) -> Vec<WasmtimeSnapshot> {
    let dir = apps_snapshot_dir();
    let app = |file: &str, capture: Box<dyn Fn() -> Vec<u8>>| WasmtimeSnapshot {
        label: format!("crates/dewasm-test-helper/snapshots/{file}"),
        path: dir.join(file),
        capture,
    };
    vec![
        app(
            "cowsay_args.stdout",
            Box::new(|| capture_app_stdout(engine, &COWSAY_ARGS)),
        ),
        app(
            "cowsay_stdin.stdout",
            Box::new(|| capture_app_stdout(engine, &COWSAY_STDIN)),
        ),
        app(
            "qjs.stdout",
            Box::new(|| capture_app_stdout(engine, &QJS_EVAL)),
        ),
        app(
            "sqlite3_shell.stdout",
            Box::new(|| capture_app_stdout(engine, &SQLITE3_SHELL)),
        ),
        app(
            "minigzip_compress.gz",
            Box::new(|| capture_gzip_compress(engine)),
        ),
        app(
            "qjs_file_io.stdout",
            Box::new(|| capture_fs_app_stdout(engine, &QJS_FILE_IO)),
        ),
        app(
            "sqlite3_shell_dbfile.stdout",
            Box::new(|| capture_fs_app_stdout(engine, &SQLITE3_SHELL_DBFILE)),
        ),
        app(
            "rg_search.stdout",
            Box::new(|| capture_fs_app_stdout(engine, &RG_SEARCH)),
        ),
        WasmtimeSnapshot {
            label: "crates/dewasm-test-helper/snapshots/qjs_repl_interactive.transcript"
                .to_string(),
            path: qjs_repl_snapshot_path(),
            capture: Box::new(|| capture_qjs_repl_transcript(engine)),
        },
    ]
}
