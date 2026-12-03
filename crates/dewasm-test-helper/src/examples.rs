//! The `.wat` examples the documents run, run with the flags the documents show.
//! Each expected output is what `wasmtime run` prints for the same program and flags.

use std::process::Output;

use dewasm_backend::Mode;

use crate::backend::BackendUnderTest;
use crate::fixtures::{fresh_scratch_dir, Wat};

fn convert_example(lang: &dyn BackendUnderTest, name: &'static str) -> String {
    let bytes = wat::parse_file(Wat::Example(name).path()).expect("parse wat");
    lang.convert_app(&bytes, Mode::Standalone, name.trim_end_matches(".wat"))
}

fn assert_output(what: &str, lang: &dyn BackendUnderTest, output: &Output, expected: Expected) {
    assert_eq!(
        (
            output.status.code(),
            String::from_utf8_lossy(&output.stdout).as_ref(),
            String::from_utf8_lossy(&output.stderr).as_ref(),
        ),
        (Some(expected.code), expected.stdout, expected.stderr),
        "{what} under {}: (exit code, stdout, stderr)",
        lang.name()
    );
}

struct Expected {
    code: i32,
    stdout: &'static str,
    stderr: &'static str,
}

/// Run `cat.wat` on files of a `--dir` directory, on a missing file, and on standard input.
/// Every backend with a file system calls it, and it is re-run under Wasmtime.
pub fn run_cat_example(lang: &dyn BackendUnderTest) {
    let notes = fresh_scratch_dir(&format!("cat-example-{}", lang.name()));
    std::fs::write(notes.join("a.txt"), "one\n").unwrap();
    std::fs::write(notes.join("b.txt"), "two\n").unwrap();
    let program = convert_example(lang, "cat.wat");
    let dirs = [("/", notes.as_path())];

    let output = lang.run_standalone_dir(&program, &dirs, &["/a.txt", "b.txt"], b"");
    let expected = Expected {
        code: 0,
        stdout: "one\ntwo\n",
        stderr: "",
    };
    assert_output("cat /a.txt b.txt", lang, &output, expected);

    let output = lang.run_standalone_dir(&program, &dirs, &["/missing.txt", "/a.txt"], b"");
    let expected = Expected {
        code: 1,
        stdout: "one\n",
        stderr: "cat: /missing.txt: cannot open\n",
    };
    assert_output("cat /missing.txt /a.txt", lang, &output, expected);

    let output = lang.run_standalone_dir(&program, &[], &[], b"piped\n");
    let expected = Expected {
        code: 0,
        stdout: "piped\n",
        stderr: "",
    };
    assert_output("cat with standard input", lang, &output, expected);
}

/// Run `printenv.wat` with no `--env`, with two, and with names that are set and not set.
/// The test process has variables of its own, so the empty first output shows none pass.
/// Every backend with WASI support calls it.
pub fn run_printenv_example(lang: &dyn BackendUnderTest) {
    let program = convert_example(lang, "printenv.wat");
    let env = ["--env", "GREETING=hello", "--env", "HOME=/home/user"];
    let lookup = [&env[..], &["HOME", "NOPE", "GREETING"]].concat();
    let runs: [(&[&str], Expected); 3] = [
        (
            &[],
            Expected {
                code: 0,
                stdout: "",
                stderr: "",
            },
        ),
        (
            &env,
            Expected {
                code: 0,
                stdout: "GREETING=hello\nHOME=/home/user\n",
                stderr: "",
            },
        ),
        (
            &lookup,
            Expected {
                code: 1,
                stdout: "/home/user\nhello\n",
                stderr: "",
            },
        ),
    ];
    for (args, expected) in runs {
        let output = lang.run_bytes(&program, args, b"");
        assert_output(&format!("printenv {args:?}"), lang, &output, expected);
    }
}
