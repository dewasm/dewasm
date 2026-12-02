//! The `codon build` step the Codon crate's test binaries share.
//! It compiles generated source to a content-addressed cache binary and hands back the path.
//! Identical programs build once.
//! The cache is keyed on the source, in a directory of the Codon version that built it.
//! Every suite in the crate shares it.
//!
//! A built binary links Codon's runtime dylibs (`libcodonrt`, `libomp`) by `@rpath`/`@loader_path`.
//! So [`run_codon_binary`] puts the toolchain's `lib` directory on every spawned run's loader path.

// Shared by several test binaries, each of which uses a subset.
#![allow(dead_code)]

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use dewasm_backend_codon::{codon_lib_dir, find_codon};

/// The loader-path environment variable for this platform.
const LOADER_PATH_VAR: &str = if cfg!(target_os = "macos") {
    "DYLD_LIBRARY_PATH"
} else {
    "LD_LIBRARY_PATH"
};

/// Compile `source` to a content-addressed cache binary and return its path.
/// `Err(Output)` carries the `codon build` failure.
/// So a piped run can report it via `status.success()`.
/// A missing `codon` toolchain is a loud failure.
/// So is a build still running at [`dewasm_test_helper::test_build_limit`].
///
/// Every suite builds *debug*, for three reasons:
/// - `-release` costs ~8x the compile time.
///   It is superlinearly worse on huge single generated functions.
/// - CI pays every `codon build` fresh.
/// - The build is semantically identical, so no release-mode verification pass is kept either.
///   The one optimizer-sensitive path is identity-fold NaN quieting.
///   It is handled at emission via the quiet-if-NaN wrappers.
pub fn build_codon(source: &str) -> Result<PathBuf, Output> {
    let codon = find_codon()
        .expect("codon toolchain not found on PATH (or $DEWASM_CODON): see docs/testing.md");

    let mut hasher = DefaultHasher::new();
    source.hash(&mut hasher);
    let hash = hasher.finish();

    let cache = cache_dir(&codon);
    ensure_runtime_dylibs(cache);
    let limit = dewasm_test_helper::test_build_limit(cfg!(feature = "ultra_slow_test"));
    dewasm_test_helper::build_cached(
        cache,
        &format!("prog-dbg-{hash:016x}"),
        source,
        "codon",
        limit,
        |src, out| {
            let mut build = Command::new(&codon);
            build.arg("build").arg("-o").arg(out).arg(src);
            build
        },
    )
}

/// The cache directory of the `codon` in use, found once per test binary.
/// The runtime libraries copied beside the binaries belong to that one version too.
fn cache_dir(codon: &Path) -> &'static Path {
    static DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        dewasm_test_helper::build_cache_dir(
            "dewasm-codon-cache",
            Command::new(codon).arg("--version"),
        )
    })
}

/// Copy Codon's runtime shared libraries next to the cache binaries once.
/// A built binary references them relative to itself (`@loader_path` on macOS).
/// So a copy beside it runs without any loader-path environment variable.
/// That matters to the WASI-testsuite runs, whose child environment is exactly the manifest's.
/// A loader-path variable added there would also reach the guest's `environ`.
fn ensure_runtime_dylibs(cache: &std::path::Path) {
    let Some(lib) = find_codon().and_then(|c| codon_lib_dir(&c)) else {
        return;
    };
    let Ok(entries) = std::fs::read_dir(&lib) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if !(name_str.ends_with(".dylib") || name_str.contains(".so")) {
            continue;
        }
        let dst = cache.join(&name);
        if !dst.exists() {
            let _ = std::fs::copy(entry.path(), &dst);
        }
    }
}

/// Run a built binary with the Codon runtime dylibs on the loader path.
pub fn run_codon_binary(bin: &std::path::Path, args: &[&str], stdin: &[u8]) -> Output {
    let mut cmd = Command::new(bin);
    cmd.args(args);
    if let Some(lib) = find_codon().and_then(|c| codon_lib_dir(&c)) {
        cmd.env(LOADER_PATH_VAR, lib);
    }
    dewasm_test_helper::run_command_bytes(&mut cmd, stdin)
}
