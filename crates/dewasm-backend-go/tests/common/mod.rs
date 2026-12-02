//! The `go build` step the Go crate's test binaries share.
//! It compiles generated source to a content-addressed cache binary and hands back the path.
//! Identical sources (for example, `cowsay_args_e2e!` and `cowsay_stdin_e2e!`) then build once.
//! The cache is keyed on the source, in a directory of the Go version that built it.
//! Every suite in the crate shares it (`e2e`, `spec`, `wasi_testsuite`, `module_name`).
//! So a program two of them happen to agree on is built once.
//!
//! The artifact's own `package` clause selects one of two layouts.
//! It is the one fact that decides how Go can build the artifact.
//!
//! - `package main`: one file, `go build` it directly.
//!   This covers standalone output and multi-module compositions in the specification's style.
//!   The test crate assembles those compositions itself.
//! - `package <name>` (library output): a Go *package*, which can only be built from a module.
//!   The source is the artifact plus whatever host glue the shared runner appended to it.
//!   Both are in that package.
//!   The source is written to `<pkg>/<pkg>.go` inside a temp module.
//!   Next to it sits a two-line `main.go` that imports it and calls the glue's `RunTest`.
//!   Some glue reaches into unexported internals (`inst.memory.data`, `*global[uint32]`).
//!   That is why the glue is appended into the package rather than written beside `main.go`.

// Shared by several test binaries, each of which uses a subset.
// A test module is compiled into every binary that declares it.
// So an item only one of them calls would otherwise warn as dead code.
#![allow(dead_code)]

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use dewasm_backend_go::find_go;

/// The cache directory of the `go` in use, found once per test binary.
fn cache_dir(go: &Path) -> &'static Path {
    static DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        dewasm_test_helper::build_cache_dir("dewasm-go-cache", Command::new(go).arg("version"))
    })
}

/// Compile `source` to a content-addressed cache binary and return its path.
/// `Err(Output)` carries the `go build` failure.
/// A piped run can then report it via `status.success()`, while a pseudo-terminal run panics on it.
/// A missing `go` toolchain is a loud failure.
/// So is a build still running at [`dewasm_test_helper::test_build_limit`].
pub fn build_go(source: &str) -> Result<PathBuf, Output> {
    let go =
        find_go().expect("go toolchain not found on PATH (or $DEWASM_GO): see docs/testing.md");

    let mut hasher = DefaultHasher::new();
    source.hash(&mut hasher);
    let hash = hasher.finish();

    // Each attempt writes sources of its own (issue #19).
    // Two threads with the same hash (the two `cowsay_*_e2e!` cases) may build at the same time.
    // A shared source path would let one truncate the file mid-read of the other's `go build`.
    let limit = dewasm_test_helper::test_build_limit(cfg!(feature = "ultra_slow_test"));
    let cache = cache_dir(&go);
    dewasm_test_helper::build_cached(cache, &format!("prog-{hash:016x}"), limit, |attempt| {
        let package = package_clause(source);
        if package == "main" {
            let src = attempt.write_input(".go", source);
            return go_build(&go, &attempt.output(), &src, None);
        }
        let dir = attempt.input("");
        let pkg_dir = dir.join(package);
        std::fs::create_dir_all(&pkg_dir).unwrap();
        std::fs::write(dir.join("go.mod"), "module dewasmtest\n\ngo 1.21\n").unwrap();
        std::fs::write(pkg_dir.join(format!("{package}.go")), source).unwrap();
        std::fs::write(
            dir.join("main.go"),
            format!(
                "package main\n\nimport \"dewasmtest/{package}\"\n\nfunc main() {{ {package}.RunTest() }}\n"
            ),
        )
        .unwrap();
        // Build the module's root package (`.`).
        // It pulls in the artifact package through the import above.
        go_build(&go, &attempt.output(), Path::new("."), Some(&dir))
    })
}

/// Build the Go module the caller has already laid out in `dir` and return the binary's path.
/// The layout is a `go.mod` at its root and `package main` files beside it.
/// Library packages the caller wrote go into directories below it.
/// The multi-module cases use this instead of [`build_go`].
/// Their artifacts are several files by design (that is what the case is about).
/// So there is no single source to key a cache on, and each case gets a fresh directory anyway.
pub fn build_go_dir(dir: &Path) -> Result<PathBuf, Output> {
    let go =
        find_go().expect("go toolchain not found on PATH (or $DEWASM_GO): see docs/testing.md");
    let bin = dir.join("prog");
    let limit = dewasm_test_helper::test_build_limit(cfg!(feature = "ultra_slow_test"));
    let build = dewasm_test_helper::build_output(
        &mut go_build(&go, &bin, Path::new("."), Some(dir)),
        limit,
    );
    if !build.status.success() {
        return Err(build);
    }
    Ok(bin)
}

/// The `go build` of `target` into `out`.
/// `cwd`, when given, is the temp module root the package layout is built from.
fn go_build(go: &Path, out: &Path, target: &Path, cwd: Option<&Path>) -> Command {
    let mut cmd = Command::new(go);
    cmd.arg("build").arg("-o").arg(out).arg(target);
    if let Some(cwd) = cwd {
        cmd.current_dir(cwd);
        // An unrelated `go.work` may sit above the temporary directory.
        // It would otherwise pull this temporary module into a workspace that does not list it.
        cmd.env("GOWORK", "off");
    }
    cmd
}

/// The package `source` declares.
/// The first line starting with `package ` is the clause itself.
/// Everything before it in generated output is `//` comments.
pub fn package_clause(source: &str) -> &str {
    source
        .lines()
        .find_map(|line| line.strip_prefix("package "))
        .map(str::trim)
        .expect("generated Go source declares a package")
}
