//! End-to-end coverage for `--dwarf-line` source back-mapping.
//!
//! Semantics-neutrality is the whole contract.
//! The flag adds source-position markers (Go `//line`, Ruby comments) and changes nothing else.
//! Each case converts the cached `cowsay-debug.wasm` both with and without the flag, then asserts:
//!
//! - (a) the flagged output carries markers into `cowsay.c`;
//! - (b) it renders and runs to the same standard output and exit status as the plain output;
//! - (c) stripping the marker lines from the flagged source yields a source equal to the plain one.
//!
//! The Go case also checks two rules of `//line`:
//!
//! - the directive is emitted at column 1, since Go honors it nowhere else;
//! - it is never emitted with a `line 0`, which `go build` rejects.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use dewasm_backend_go::find_go;
use dewasm_backend_ruby::find_ruby;

fn dewasm_bin() -> &'static str {
    env!("CARGO_BIN_EXE_dewasm")
}

/// The cached `cowsay-debug.wasm`; a missing cache fails loud, never skips.
fn cowsay_debug_wasm() -> PathBuf {
    let p =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/apps/cache/cowsay-debug.wasm");
    assert!(
        p.exists(),
        "cowsay-debug not cached: run examples/apps/setup.sh (see docs/testing.md)"
    );
    p
}

/// The argument each converted program runs with, and what `wasmtime` prints for it.
const COWSAY_ARG: &str = "Hello";
const COWSAY_STDOUT: &str = r"
 _______
< Hello >
 -------
        \   ^__^
         \  (oo)\_______
            (__)\       )\/\
                ||----w |
                ||     ||
";

fn tempdir(tag: &str) -> PathBuf {
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "dewasm-dwarf-line-{}-{}-{tag}",
        std::process::id(),
        COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn run_dewasm(args: &[&str]) -> Output {
    Command::new(dewasm_bin())
        .args(args)
        .output()
        .expect("spawn dewasm")
}

/// Convert `cowsay-debug.wasm` to `target` at `out`, with `--dwarf-line` if and only if `dwarf`.
fn convert(target: &str, out: &Path, dwarf: bool) -> String {
    let wasm = cowsay_debug_wasm();
    let mut args = vec![
        wasm.to_str().unwrap(),
        "-t",
        target,
        "-m",
        "standalone",
        "-o",
        out.to_str().unwrap(),
    ];
    if dwarf {
        args.push("--dwarf-line");
    }
    let r = run_dewasm(&args);
    assert!(
        r.status.success(),
        "{target} convert (dwarf={dwarf}) failed: {}",
        String::from_utf8_lossy(&r.stderr)
    );
    std::fs::read_to_string(out).unwrap()
}

/// `go build` a program in its own directory and run it, returning (`stdout`, exit code).
/// A missing toolchain fails loud.
fn run_go(prog: &Path) -> (String, i32) {
    let go =
        find_go().expect("go toolchain not found on PATH (or $DEWASM_GO): see docs/testing.md");
    let dir = prog.parent().unwrap();
    let bin = dir.join("prog_bin");
    let build = Command::new(&go)
        .arg("build")
        .arg("-o")
        .arg(&bin)
        .arg(prog.file_name().unwrap())
        .current_dir(dir)
        .output()
        .expect("spawn go build");
    assert!(
        build.status.success(),
        "go build failed:\n{}",
        String::from_utf8_lossy(&build.stderr)
    );
    let out = Command::new(&bin)
        .arg(COWSAY_ARG)
        .current_dir(dir)
        .output()
        .expect("spawn go program");
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        out.status.code().unwrap_or(-1),
    )
}

fn run_ruby(prog: &Path) -> (String, i32) {
    let ruby =
        find_ruby().expect("ruby >= 4.0 not found on PATH (or $DEWASM_RUBY): see docs/testing.md");
    let out = Command::new(ruby)
        .arg(prog)
        .arg(COWSAY_ARG)
        .current_dir(prog.parent().unwrap())
        .output()
        .expect("spawn ruby");
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        out.status.code().unwrap_or(-1),
    )
}

/// Drop the source-line marker lines, so the remainder must equal the plain (no-flag) output.
/// `is_marker` recognizes a backend's marker line.
fn strip_markers(src: &str, is_marker: impl Fn(&str) -> bool) -> String {
    src.lines()
        .filter(|l| !is_marker(l))
        .map(|l| format!("{l}\n"))
        .collect()
}

/// A Ruby source-line marker: `# <path>:<line>` (possibly after indentation).
fn is_comment_marker(line: &str) -> bool {
    is_marker_after(line, "# ")
}

/// A source-line marker written as the comment `<comment><path>:<line>` (possibly after indentation).
fn is_marker_after(line: &str, comment: &str) -> bool {
    let t = line.trim_start();
    let Some(rest) = t.strip_prefix(comment) else {
        return false;
    };
    match rest.rsplit_once(':') {
        Some((_, num)) => !num.is_empty() && num.bytes().all(|b| b.is_ascii_digit()),
        None => false,
    }
}

#[test]
fn go_dwarf_line_markers_are_neutral_and_build() {
    let dir = tempdir("go");
    // Distinct directories so each program builds in isolation.
    let pdir = dir.join("plain");
    let ddir = dir.join("dwarf");
    std::fs::create_dir_all(&pdir).unwrap();
    std::fs::create_dir_all(&ddir).unwrap();
    let plain_path = pdir.join("main.go");
    let dwarf_path = ddir.join("main.go");

    let plain = convert("go", &plain_path, false);
    let dwarf = convert("go", &dwarf_path, true);

    assert!(
        dwarf
            .lines()
            .any(|l| l.starts_with("//line ") && l.contains("cowsay.c")),
        "expected //line directives into cowsay.c"
    );
    // Go honors `//line` only at column 1: no indentation, never `line 0`.
    for l in dwarf
        .lines()
        .filter(|l| l.trim_start().starts_with("//line "))
    {
        assert!(
            l.starts_with("//line "),
            "//line directive must sit at column 1, got: {l:?}"
        );
        let after = l.rsplit(':').next().unwrap();
        assert_ne!(after, "0", "//line must never carry line 0: {l:?}");
    }

    let stripped = strip_markers(&dwarf, |l| l.starts_with("//line "));
    assert_eq!(
        stripped, plain,
        "flagged Go source must equal plain after stripping //line"
    );

    let (out_p, code_p) = run_go(&plain_path);
    let (out_d, code_d) = run_go(&dwarf_path);
    assert_eq!(out_p, &COWSAY_STDOUT[1..]);
    assert_eq!((out_p, code_p), (out_d, code_d));
}

#[test]
fn ruby_dwarf_line_markers_are_neutral_and_run() {
    let dir = tempdir("ruby");
    let plain_path = dir.join("plain.rb");
    let dwarf_path = dir.join("dwarf.rb");

    let plain = convert("ruby", &plain_path, false);
    let dwarf = convert("ruby", &dwarf_path, true);

    assert!(
        dwarf
            .lines()
            .any(|l| is_comment_marker(l) && l.contains("cowsay.c")),
        "expected a Ruby comment marker into cowsay.c"
    );

    let stripped = strip_markers(&dwarf, is_comment_marker);
    assert_eq!(
        stripped, plain,
        "flagged Ruby source must equal plain after stripping markers"
    );

    let (out_p, code_p) = run_ruby(&plain_path);
    let (out_d, code_d) = run_ruby(&dwarf_path);
    assert_eq!(out_p, &COWSAY_STDOUT[1..]);
    assert_eq!((out_p, code_p), (out_d, code_d));
}

/// Every other target accepts `--dwarf-line` and changes nothing but its comments.
/// Python, Perl, Codon, Emacs Lisp, and Vim9 script render the markers as comments.
/// Bash and Java drop them, so their output equals the plain output.
/// Running the programs is the Go and Ruby cases' business.
#[test]
fn dwarf_line_flag_changes_only_comments_in_other_targets() {
    for (target, comment) in [
        ("python", Some("# ")),
        ("perl", Some("# ")),
        ("codon", Some("# ")),
        ("elisp", Some(";; ")),
        ("vim9", Some("# ")),
        ("bash", None),
        ("java", None),
    ] {
        let dir = tempdir(target);
        let plain = convert(target, &dir.join(format!("plain.{target}")), false);
        let dwarf = convert(target, &dir.join(format!("dwarf.{target}")), true);
        if let Some(comment) = comment {
            let is_marker = |l: &str| is_marker_after(l, comment);
            assert!(
                dwarf
                    .lines()
                    .any(|l| is_marker(l) && l.contains("cowsay.c")),
                "expected a {target} comment marker into cowsay.c"
            );
            assert_eq!(
                strip_markers(&dwarf, is_marker),
                plain,
                "flagged {target} source must equal plain after stripping markers"
            );
        } else {
            assert_eq!(dwarf, plain, "{target} must drop the markers");
        }
    }
}
