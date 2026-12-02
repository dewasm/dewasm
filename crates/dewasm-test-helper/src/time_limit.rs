//! Time limits on child processes, and the limit of one compiler build.

use std::io;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};

/// The environment variable that sets the limit of one compiler build, in seconds.
pub const BUILD_TIMEOUT_VAR: &str = "DEWASM_BUILD_TIMEOUT";

/// The build limit of a test run without the `ultra` category.
/// Its longest build takes about a minute on a CI runner.
const TEST_BUILD_LIMIT: Duration = Duration::from_secs(600);

/// The build limit of a test run with the `ultra` category.
/// Its largest build, Go's packed CRuby case, takes about ten minutes alone.
const ULTRA_TEST_BUILD_LIMIT: Duration = Duration::from_secs(1800);

/// The limit of one compiler build: `$DEWASM_BUILD_TIMEOUT`, or `default`.
pub fn build_timeout(default: Duration) -> Result<Duration> {
    parse_build_timeout(std::env::var(BUILD_TIMEOUT_VAR).ok().as_deref(), default)
}

fn parse_build_timeout(value: Option<&str>, default: Duration) -> Result<Duration> {
    let Some(value) = value else {
        return Ok(default);
    };
    let seconds: u64 = value.trim().parse().with_context(|| {
        format!("${BUILD_TIMEOUT_VAR} must be an integer number of seconds, got {value:?}")
    })?;
    Ok(Duration::from_secs(seconds))
}

/// The limit of one compiler build in a test run that includes the `ultra` category or not.
/// An invalid `$DEWASM_BUILD_TIMEOUT` is a loud failure.
pub fn test_build_limit(ultra: bool) -> Duration {
    let default = if ultra {
        ULTRA_TEST_BUILD_LIMIT
    } else {
        TEST_BUILD_LIMIT
    };
    build_timeout(default).unwrap_or_else(|e| panic!("{e:#}"))
}

/// The message for the build `what` killed at `limit`.
pub fn build_timeout_message(what: &str, limit: Duration) -> String {
    format!(
        "{what} timed out after {} s and was killed; ${BUILD_TIMEOUT_VAR} sets the limit in seconds",
        limit.as_secs()
    )
}

/// Run the build `command` to its exit with no `stdin`, and capture its output.
/// A build still running at `limit` is killed with its children, and this panics.
pub fn build_output(command: &mut Command, limit: Duration) -> Output {
    output_within(command, limit)
        .unwrap_or_else(|e| panic!("spawn {command:?}: {e}"))
        .unwrap_or_else(|| panic!("{}", build_timeout_message(&format!("{command:?}"), limit)))
}

/// Run `command` to its exit with no `stdin`, and capture its output.
/// At `limit` the command is killed with every process below it, and the result is `None`.
pub fn output_within(command: &mut Command, limit: Duration) -> io::Result<Option<Output>> {
    let child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let watchdog = Watchdog::arm(child.id(), limit);
    let output = child.wait_with_output()?;
    Ok((!watchdog.disarm()).then_some(output))
}

/// A thread that kills the process tree under `root` once `limit` has passed.
/// [`Watchdog::disarm`] stops it before that.
pub struct Watchdog {
    done: Arc<AtomicBool>,
    killed: Arc<AtomicBool>,
    thread: std::thread::JoinHandle<()>,
}

impl Watchdog {
    pub fn arm(root: u32, limit: Duration) -> Self {
        let done = Arc::new(AtomicBool::new(false));
        let killed = Arc::new(AtomicBool::new(false));
        let thread = {
            let (done, killed) = (Arc::clone(&done), Arc::clone(&killed));
            std::thread::spawn(move || {
                let deadline = Instant::now() + limit;
                loop {
                    if done.load(Ordering::Relaxed) {
                        return;
                    }
                    let now = Instant::now();
                    if now >= deadline {
                        killed.store(true, Ordering::Relaxed);
                        kill_tree(root);
                        return;
                    }
                    std::thread::park_timeout(deadline - now);
                }
            })
        };
        Watchdog {
            done,
            killed,
            thread,
        }
    }

    /// Stop the watch; `true` when the tree was killed at the limit.
    pub fn disarm(self) -> bool {
        self.done.store(true, Ordering::Relaxed);
        self.thread.thread().unpark();
        let _ = self.thread.join();
        self.killed.load(Ordering::Relaxed)
    }
}

/// `kill -9` the process `root` and every process below it.
///
/// Killing `root` alone is not enough: a child it started keeps the output pipes open.
/// The reader then waits for that child, however long it runs.
/// Each process is stopped before its children are listed, so it cannot start one more unseen.
/// The processes stay in the caller's process group, so an interrupt at the terminal reaches them.
fn kill_tree(root: u32) {
    let signal = |name: &str, pids: &[u32]| {
        let pids = pids.iter().map(u32::to_string);
        let _ = Command::new("kill").arg(name).args(pids).output();
    };
    let mut tree = vec![root];
    let mut next = 0;
    while next < tree.len() {
        let parent = tree[next];
        next += 1;
        signal("-STOP", &[parent]);
        if let Ok(out) = Command::new("pgrep")
            .args(["-P", &parent.to_string()])
            .output()
        {
            let children = String::from_utf8_lossy(&out.stdout);
            tree.extend(
                children
                    .lines()
                    .filter_map(|line| line.trim().parse::<u32>().ok()),
            );
        }
    }
    signal("-KILL", &tree);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    fn shell(script: &str) -> Command {
        let mut command = Command::new("sh");
        command.args(["-c", script]);
        command
    }

    #[test]
    fn a_command_within_its_limit_gives_its_output() {
        let output = output_within(
            &mut shell("echo to-stdout; echo to-stderr >&2; exit 3"),
            Duration::from_secs(30),
        )
        .unwrap()
        .expect("within the limit");
        assert_eq!(output.status.code(), Some(3));
        assert_eq!(output.stdout, b"to-stdout\n");
        assert_eq!(output.stderr, b"to-stderr\n");
    }

    #[test]
    fn a_command_past_its_limit_ends_with_its_children() {
        let started = Instant::now();
        let output = output_within(&mut shell("sleep 60 & wait"), Duration::ZERO).unwrap();
        assert!(output.is_none());
        assert!(started.elapsed() < Duration::from_secs(30));
    }

    #[test]
    fn a_build_past_its_limit_panics_with_the_timeout_message() {
        let panic =
            std::panic::catch_unwind(|| build_output(&mut shell("sleep 60"), Duration::ZERO))
                .unwrap_err();
        let message = panic.downcast_ref::<String>().unwrap();
        assert!(message.contains("timed out after 0 s"), "{message}");
    }

    #[test]
    fn killing_a_tree_ends_the_children_the_root_started() {
        // The shell prints a line once its child exists, and then waits for that child.
        let mut child = shell("sleep 60 & echo started; wait")
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdout = std::io::BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        std::io::BufRead::read_line(&mut stdout, &mut line).unwrap();
        assert_eq!(line, "started\n");

        let killed_at = Instant::now();
        kill_tree(child.id());

        // The pipe reaches its end only when every process that held it is gone.
        // A child left alive would hold it for the rest of its 60 s.
        let mut rest = String::new();
        stdout.read_to_string(&mut rest).unwrap();
        child.wait().unwrap();
        assert!(killed_at.elapsed() < Duration::from_secs(30));
    }

    #[test]
    fn the_variable_overrides_the_default_build_limit() {
        let default = Duration::from_secs(600);
        assert_eq!(parse_build_timeout(None, default).unwrap(), default);
        assert_eq!(
            parse_build_timeout(Some("1200"), default).unwrap(),
            Duration::from_secs(1200)
        );
        assert!(parse_build_timeout(Some("20m"), default).is_err());
    }

    #[test]
    fn the_timeout_message_names_the_limit_and_the_variable() {
        let message = build_timeout_message("codon build", Duration::from_secs(600));
        assert!(
            message.contains("codon build timed out after 600 s"),
            "{message}"
        );
        assert!(message.contains("$DEWASM_BUILD_TIMEOUT"), "{message}");
    }
}
