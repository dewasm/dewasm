//! Where a compiled backend's test suites keep what they built.

use std::cell::RefCell;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use crate::time_limit::{build_timeout_message, output_within};

/// The directory of the build cache `name` for the toolchain `version_command` reports.
/// A cache keyed on the source alone hands a later toolchain what an earlier one built.
/// The later toolchain then never compiles that source, so a break in it stays hidden.
/// A binary may also load a runtime library of the other version from beside it.
///
/// The directory is created; a toolchain that cannot report its version is a loud failure.
pub fn build_cache_dir(name: &str, version_command: &mut Command) -> PathBuf {
    let output = version_command
        .output()
        .unwrap_or_else(|e| panic!("spawn {version_command:?}: {e}"));
    assert!(
        output.status.success(),
        "{version_command:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let mut version = output.stdout;
    version.extend_from_slice(&output.stderr);
    let dir = versioned_dir(&std::env::temp_dir(), name, &version);
    std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("create {}: {e}", dir.display()));
    dir
}

/// One attempt of [`build_cached`]: the paths its command may write.
pub struct BuildAttempt {
    cache: PathBuf,
    name: String,
    inputs: RefCell<Vec<PathBuf>>,
}

impl BuildAttempt {
    /// Where the command writes its output, a file or a directory.
    pub fn output(&self) -> PathBuf {
        self.cache.join(&self.name)
    }

    /// A path for an input of the command, ending in `suffix`.
    /// An input is removed after a success.
    /// It stays after a failure or a kill, so the command in the message can run again.
    pub fn input(&self, suffix: &str) -> PathBuf {
        let path = self.cache.join(format!("src-{}{suffix}", self.name));
        self.inputs.borrow_mut().push(path.clone());
        path
    }

    /// Write `contents` to a new input ending in `suffix`, and return its path.
    pub fn write_input(&self, suffix: &str, contents: &str) -> PathBuf {
        let path = self.input(suffix);
        std::fs::write(&path, contents).unwrap_or_else(|e| panic!("write {}: {e}", path.display()));
        path
    }

    /// Remove the output and every file named after it, such as an object file.
    fn remove_outputs(&self) {
        let prefix = format!("{}.", self.name);
        let Ok(entries) = std::fs::read_dir(&self.cache) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name == self.name || name.starts_with(&prefix) {
                remove_path(&entry.path());
            }
        }
    }

    fn remove_inputs(&self) {
        for input in self.inputs.borrow().iter() {
            remove_path(input);
        }
    }
}

fn remove_path(path: &Path) {
    let _ = if path.is_dir() {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    };
}

/// Build into the cache entry `key` under `cache`, and return the entry's path.
/// An entry already there is returned without a build.
/// `prepare` writes the inputs of the build and returns the command that builds them.
/// `Err` carries the output of a command that failed.
///
/// A command still running at `limit` is killed with its children, and the build panics.
/// No output of it stays in `cache`, so a later run builds the program again.
pub fn build_cached(
    cache: &Path,
    key: &str,
    limit: Duration,
    prepare: impl FnOnce(&BuildAttempt) -> Command,
) -> Result<PathBuf, Output> {
    static ATTEMPTS: AtomicU64 = AtomicU64::new(0);

    let entry = cache.join(key);
    if entry.exists() {
        return Ok(entry);
    }

    // Two threads with the same key may build at the same time.
    // So each attempt writes files of its own, and only the final rename onto the key is shared.
    // A rename is atomic.
    let attempt = BuildAttempt {
        cache: cache.to_path_buf(),
        name: format!(
            "{key}.{}.{}",
            std::process::id(),
            ATTEMPTS.fetch_add(1, Ordering::Relaxed)
        ),
        inputs: RefCell::new(Vec::new()),
    };
    let mut command = prepare(&attempt);
    let Some(output) =
        output_within(&mut command, limit).unwrap_or_else(|e| panic!("spawn {command:?}: {e}"))
    else {
        attempt.remove_outputs();
        panic!("{}", build_timeout_message(&format!("{command:?}"), limit));
    };
    if !output.status.success() {
        return Err(output);
    }
    attempt.remove_inputs();
    if let Err(e) = std::fs::rename(attempt.output(), &entry) {
        // A directory cannot be renamed onto one that another attempt has already put there.
        if !entry.exists() {
            panic!("move {} into the cache: {e}", attempt.output().display());
        }
        attempt.remove_outputs();
    }
    Ok(entry)
}

fn versioned_dir(root: &Path, name: &str, version: &[u8]) -> PathBuf {
    let mut hasher = DefaultHasher::new();
    version.hash(&mut hasher);
    root.join(name).join(format!("{:016x}", hasher.finish()))
}

#[cfg(test)]
mod tests {
    use super::{build_cached, versioned_dir, BuildAttempt};
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::time::Duration;

    fn empty_cache(name: &str) -> PathBuf {
        crate::fresh_scratch_dir(&format!("build-cache-{name}"))
    }

    fn shell(script: &str, out: &Path) -> Command {
        let mut command = Command::new("sh");
        command.args(["-c", script, "sh"]).arg(out);
        command
    }

    fn file_names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_built_program_is_served_from_the_cache() {
        let cache = empty_cache("served");
        let limit = Duration::from_secs(30);
        let build = |attempt: &BuildAttempt| {
            attempt.write_input(".txt", "source");
            shell(r#"printf built > "$1""#, &attempt.output())
        };
        let entry = build_cached(&cache, "prog", limit, build).unwrap();
        assert_eq!(std::fs::read(&entry).unwrap(), b"built");
        assert_eq!(file_names(&cache), ["prog"]);

        let again = build_cached(&cache, "prog", limit, |_| {
            unreachable!("a cached program is not built again")
        });
        assert_eq!(again.unwrap(), entry);
    }

    #[test]
    fn a_failed_build_gives_its_output_and_no_entry() {
        let cache = empty_cache("failed");
        let build = |attempt: &BuildAttempt| {
            attempt.write_input(".txt", "source");
            shell("echo no-such-name >&2; exit 1", &attempt.output())
        };
        let output = build_cached(&cache, "prog", Duration::from_secs(30), build).unwrap_err();
        assert_eq!(output.stderr, b"no-such-name\n");
        assert!(!cache.join("prog").exists());
    }

    #[test]
    fn a_directory_another_attempt_cached_first_is_served() {
        let cache = empty_cache("raced");
        let build = |attempt: &BuildAttempt| {
            std::fs::create_dir_all(cache.join("classes")).unwrap();
            std::fs::write(cache.join("classes").join("first"), b"").unwrap();
            shell(r#"mkdir "$1" && touch "$1/second""#, &attempt.output())
        };
        let entry = build_cached(&cache, "classes", Duration::from_secs(30), build).unwrap();
        assert_eq!(file_names(&entry), ["first"]);
        assert_eq!(file_names(&cache), ["classes"]);
    }

    #[test]
    fn a_build_past_its_limit_fails_and_leaves_only_its_source() {
        let cache = empty_cache("killed");
        // The files a compiler writes before its limit: an object file and a partial binary.
        let build = |attempt: &BuildAttempt| {
            attempt.write_input(".txt", "source");
            let out = attempt.output();
            std::fs::write(&out, b"partial").unwrap();
            std::fs::write(format!("{}.o", out.display()), b"partial").unwrap();
            shell("sleep 60", &out)
        };
        let panic =
            std::panic::catch_unwind(|| build_cached(&cache, "prog", Duration::ZERO, build))
                .unwrap_err();
        let message = panic.downcast_ref::<String>().unwrap();
        assert!(message.contains("timed out after 0 s"), "{message}");
        assert!(message.contains("$DEWASM_BUILD_TIMEOUT"), "{message}");
        let names = file_names(&cache);
        assert!(
            names.len() == 1 && names[0].starts_with("src-prog."),
            "{names:?}"
        );
    }

    #[test]
    fn two_toolchain_versions_do_not_share_a_directory() {
        let root = Path::new("/tmp");
        let old = versioned_dir(root, "dewasm-codon-cache", b"0.20.1\n");
        let new = versioned_dir(root, "dewasm-codon-cache", b"0.20.7\n");
        assert_ne!(old, new);
        assert_eq!(old, versioned_dir(root, "dewasm-codon-cache", b"0.20.1\n"));
        assert_eq!(old.parent(), new.parent());
    }
}
