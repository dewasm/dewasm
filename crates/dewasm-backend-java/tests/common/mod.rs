//! The one compile-and-cache recipe shared by the Java suites.
//! Those are `spec`, `e2e`, `wasi_testsuite`, and `memory_grow`.
//! Only the Java backend compiles to a class directory, so each of those suites needs this step.
//! Four copies of it also kept four cache namespaces.
//! Identical sources then compiled once per suite.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::Output;

use dewasm_backend_java::javac_command;

/// Compile `source` (a single `Main.java`) into a content-addressed cache of class directories.
/// Return the class directory's path.
/// `Err(Output)` carries the `javac` failure.
/// A caller can hand it straight back if it reports compile errors through `status.success()`.
/// A caller that treats a compile failure as a bug panics on it.
/// A missing `javac` is a loud failure (from `javac_command`).
/// So is a build still running at [`dewasm_test_helper::test_build_limit`].
///
/// The cache is keyed on the source, in a directory of the `javac` version that built it.
/// Every suite in the crate shares it.
/// These all land in the same namespace:
///
/// - the specification harness's `Main.java` for a `.wast` file;
/// - the e2e glue programs;
/// - the `wasi_testsuite` drivers.
///
/// So a source two suites happen to agree on is compiled once.
pub fn build_java(source: &str) -> Result<PathBuf, Output> {
    let mut hasher = DefaultHasher::new();
    source.hash(&mut hasher);
    let hash = hasher.finish();

    let limit = dewasm_test_helper::test_build_limit(cfg!(feature = "ultra_slow_test"));
    dewasm_test_helper::build_cached(cache_dir(), &format!("cls-{hash:016x}"), limit, |attempt| {
        // `javac` takes the public class `Main` only from a file named `Main.java`.
        let src = attempt.input("").join("Main.java");
        std::fs::create_dir_all(src.parent().unwrap()).unwrap();
        std::fs::write(&src, source).unwrap();
        let classdir = attempt.output();
        std::fs::create_dir_all(&classdir).unwrap();
        let mut javac = javac_command();
        javac.arg("-d").arg(classdir).arg(src);
        javac
    })
}

/// The cache directory of the `javac` in use, found once per test binary.
fn cache_dir() -> &'static Path {
    static DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        dewasm_test_helper::build_cache_dir("dewasm-java-cache", javac_command().arg("-version"))
    })
}
