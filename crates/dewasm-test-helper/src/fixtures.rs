//! Fixture paths and the one conversion policy the e2e suites share.
//! Paths resolve from the consuming crate via `CARGO_MANIFEST_DIR`.
//! Every crate that uses this helper sits at `crates/<x>/`.
//! So `../../` still reaches the repository root.

use std::path::{Path, PathBuf};

use dewasm_backend::{Backend, GenOptions, Mode, RuntimeLinkage};

/// `examples/wat/`, home of the `.wat` examples the documents run.
pub fn examples_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/wat")
}

/// `crates/dewasm-test-helper/fixtures/wat/`, home of the `.wat` files only tests run.
pub fn wat_fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/wat")
}

/// A hand-written `.wat` file that a case runs, named by the directory that holds it.
#[derive(Clone, Copy, Debug)]
pub enum Wat {
    /// A file in [`examples_dir`].
    Example(&'static str),
    /// A file in [`wat_fixtures_dir`].
    Fixture(&'static str),
}

impl Wat {
    pub fn path(self) -> PathBuf {
        match self {
            Wat::Example(name) => examples_dir().join(name),
            Wat::Fixture(name) => wat_fixtures_dir().join(name),
        }
    }
}

/// `examples/apps/cache/`, populated by `examples/apps/setup.sh`.
pub fn apps_cache_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/apps/cache")
}

/// `examples/apps/fixtures/`, home of our own committed app-driver fixtures:
///
/// * the QuickJS `.js` script the file system app cases run;
/// * the `rg`/`gzip` search-and-compress fixture trees;
/// * the ExifTool image fixture.
pub fn apps_fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/apps/fixtures")
}

/// `examples/apps/snapshots/`, the checked-in snapshot outputs captured once from `wasmtime`.
/// So the suite does not need it installed.
pub fn apps_snapshot_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/apps/snapshots")
}

/// A fresh, empty scratch directory under the system temporary directory keyed by `name`.
/// So cases running in parallel never share host state.
pub fn fresh_scratch_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("dewasm-app-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

pub fn convert_bytes(backend: &dyn Backend, bytes: &[u8], mode: Mode, name: &str) -> String {
    let module = dewasm_core::build_module(bytes).expect("build IR");
    let source = backend
        .generate(
            &module,
            &GenOptions {
                mode,
                module_name: name.to_string(),
                runtime: RuntimeLinkage::Embedded,
                default_wasi: true,
                data_file: None,
                function_names: false,
            },
        )
        .expect("generate")
        .remove(0)
        .contents;
    // The primary source is always UTF-8 (generated code).
    // Only the optional data file is raw bytes.
    // This helper only ever asks for the primary file (`data_file: None`).
    String::from_utf8(source).expect("generated source is valid UTF-8")
}

pub fn convert(backend: &dyn Backend, wat_path: &Path, mode: Mode, name: &str) -> String {
    let bytes = wat::parse_file(wat_path).expect("parse wat");
    convert_bytes(backend, &bytes, mode, name)
}

/// Codegen recurses with the IR's control-flow nesting.
/// SQLite's deepest functions exceed the 2 MiB test-thread default stack.
/// So app conversion runs on a larger stack.
pub fn convert_on_big_stack(
    backend: &(dyn Backend + Sync),
    bytes: &[u8],
    mode: Mode,
    name: &str,
) -> String {
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .stack_size(64 << 20)
            .spawn_scoped(scope, || convert_bytes(backend, bytes, mode, name))
            .expect("spawn codegen thread")
            .join()
            .expect("codegen thread")
    })
}
