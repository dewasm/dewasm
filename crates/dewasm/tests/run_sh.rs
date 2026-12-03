//! `examples/apps/run.sh`: one command app and one library app, each run under Ruby.
//! The expected output is the one the app suites already check for the same arguments.
//! The script gets this crate's `dewasm` binary, so it does not build one with `cargo run`.

use std::path::Path;
use std::process::{Command, Output};

use dewasm_test_helper::{apps_cache_dir, AppCase, CApiCase, COWSAY_ARGS, PCAP_COMPILE};

fn run_sh(args: &[&str]) -> Output {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/apps/run.sh");
    Command::new("bash")
        .arg(script)
        .args(args)
        .env("DEWASM", env!("CARGO_BIN_EXE_dewasm"))
        .output()
        .expect("spawn examples/apps/run.sh")
}

fn assert_runs(args: &[&str], expect_stdout: &str) {
    assert!(
        apps_cache_dir().exists(),
        "the app cache is missing: run examples/apps/setup.sh (see docs/testing.md)"
    );
    let output = run_sh(args);
    assert!(
        output.status.success(),
        "run.sh {args:?} failed: {}\n{}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        expect_stdout,
        "run.sh {args:?}"
    );
}

#[test]
fn run_sh_runs_a_command_app() {
    let AppCase { args, .. } = COWSAY_ARGS;
    assert_runs(
        &[&["ruby", "cowsay"], args].concat(),
        COWSAY_ARGS.expect_stdout,
    );
}

#[test]
fn run_sh_runs_a_library_app_with_its_driver() {
    let CApiCase { args, .. } = PCAP_COMPILE;
    assert_runs(
        &[&["ruby", "pcap"], args].concat(),
        PCAP_COMPILE.expect_stdout,
    );
}

#[test]
fn run_sh_rejects_an_unknown_app_with_its_usage() {
    let output = run_sh(&["ruby", "no-such-app"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).starts_with("usage: examples/apps/run.sh"));
}
