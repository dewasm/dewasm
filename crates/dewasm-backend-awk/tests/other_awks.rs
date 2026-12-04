//! The cases of `e2e.rs` that need no glue, run under gawk and the One True Awk (`nawk`).
//! The output is a POSIX awk program, and these two are the other awks it is checked on.
//! `e2e.rs` and the specification harness run mawk.
//!
//! The specification harness passes on gawk too, with `DEWASM_AWK=gawk`.
//! It does not on the One True Awk, which turns -0 into +0 in every assignment.
//! That interpreter also stops a call of more than 50 arguments and locals.
//! So it cannot call a function of more than 24 parameter words.
//!
//! The library and multi-module cases are left to `e2e.rs`.
//! Their glue writes bytes with `printf "%c"`, which gawk writes as a character of the locale.

use std::path::PathBuf;
use std::process::{Command, Output};

use dewasm_backend::Backend;
use dewasm_backend_awk::{runs_awk, AwkBackend};
use dewasm_test_helper::BackendUnderTest;

pub struct OtherAwk(&'static str);

impl BackendUnderTest for OtherAwk {
    fn name(&self) -> &'static str {
        self.0
    }

    fn backend(&self) -> &'static (dyn Backend + Sync) {
        &AwkBackend
    }

    /// The gawk of mise is a script that puts its directory first on `PATH`, then runs gawk.
    /// gawk names the program it runs as, so a test of the guest's `PATH` sees the `PATH` it got.
    fn interpreter(&self) -> PathBuf {
        let awk = runs_awk(self.0)
            .unwrap_or_else(|| panic!("{} not found on PATH: see docs/testing.md", self.0));
        if self.0 != "gawk" {
            return awk;
        }
        let out = Command::new(&awk)
            .arg(r#"BEGIN { print PROCINFO["argv"][0] }"#)
            .output()
            .expect("run gawk");
        PathBuf::from(String::from_utf8_lossy(&out.stdout).trim())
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
}

macro_rules! other_awk_cases {
    ($module:ident, $awk:expr) => {
        mod $module {
            use super::OtherAwk;

            const AWK: OtherAwk = OtherAwk($awk);

            dewasm_test_helper::wasi_suite!(AWK, Stdio);
            dewasm_test_helper::wasi_suite!(AWK, ArgsEnv);
            dewasm_test_helper::wasi_suite!(AWK, ClockRandom);
            dewasm_test_helper::standalone_env_e2e!(AWK);
            dewasm_test_helper::printenv_example_e2e!(AWK);
            dewasm_test_helper::deep_recursion_e2e!(AWK);
            dewasm_test_helper::folded_temp_reuse_e2e!(AWK);
            dewasm_test_helper::memory_operand_wrap_e2e!(AWK);
            dewasm_test_helper::cowsay_args_e2e!(AWK);
            dewasm_test_helper::cowsay_stdin_e2e!(AWK);
            dewasm_test_helper::gzip_e2e!(AWK);
            dewasm_test_helper::qjs_eval_e2e!(AWK);
            dewasm_test_helper::sqlite3_shell_e2e!(AWK);
        }
    };
}

other_awk_cases!(gawk, "gawk");
other_awk_cases!(nawk, "nawk");
