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
//!
//! Its `/*line*/` directives at the start of a statement line are markers too.
//!
//! The trap trace case runs a program that traps two calls deep.
//! A standalone program converted with the flag then prints each frame at its source line.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use dewasm_backend_bash::find_bash5;
use dewasm_backend_go::find_go;
use dewasm_backend_java::{find_java, find_javac};
use dewasm_backend_perl::find_perl;
use dewasm_backend_python::find_python;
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
/// A `module_name` converts in library mode under that name, and `None` in standalone mode.
fn convert(target: &str, out: &Path, module_name: Option<&str>, dwarf: bool) -> String {
    let wasm = cowsay_debug_wasm();
    let mut args = vec![
        wasm.to_str().unwrap(),
        "-t",
        target,
        "-o",
        out.to_str().unwrap(),
    ];
    match module_name {
        Some(name) => args.extend(["-m", "library", "--module-name", name]),
        None => args.extend(["-m", "standalone"]),
    }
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

/// A source-line marker: the comment `<comment><path>:<line>`, possibly after indentation.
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

/// `line` without a `/*line :L:C*/ ` directive after its indentation.
fn strip_go_line_prefix(line: &str) -> String {
    let body = line.trim_start_matches('\t');
    let indent = &line[..line.len() - body.len()];
    match body
        .strip_prefix("/*line :")
        .and_then(|rest| rest.split_once("*/ "))
    {
        Some((_, rest)) => format!("{indent}{rest}"),
        None => line.to_string(),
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

    // The standalone main gains the trap trace with the flag, so the text check uses a library.
    let plain = convert("go", &dir.join("plain_lib.go"), Some("cowsay"), false);
    let dwarf = convert("go", &dir.join("dwarf_lib.go"), Some("cowsay"), true);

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

    assert!(
        dwarf
            .lines()
            .any(|l| l.trim_start().starts_with("/*line :")),
        "expected /*line*/ directives"
    );
    let stripped = strip_markers(&dwarf, |l| l.starts_with("//line "));
    let stripped: String = stripped
        .lines()
        .map(|l| format!("{}\n", strip_go_line_prefix(l)))
        .collect();
    assert_eq!(
        stripped, plain,
        "flagged Go source must equal plain after stripping //line and /*line*/"
    );

    convert("go", &plain_path, None, false);
    convert("go", &dwarf_path, None, true);
    let (out_p, code_p) = run_go(&plain_path);
    let (out_d, code_d) = run_go(&dwarf_path);
    assert_eq!(out_p, &COWSAY_STDOUT[1..]);
    assert_eq!((out_p, code_p), (out_d, code_d));
}

/// The Ruby standalone main gains the trap trace with the flag.
/// So the comment-only check converts in library mode, which has no main.
#[test]
fn ruby_dwarf_line_markers_are_neutral_and_run() {
    let dir = tempdir("ruby");
    let plain_path = dir.join("plain.rb");
    let dwarf_path = dir.join("dwarf.rb");

    let plain = convert("ruby", &dir.join("plain_lib.rb"), Some("Cowsay"), false);
    let dwarf = convert("ruby", &dir.join("dwarf_lib.rb"), Some("Cowsay"), true);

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

    convert("ruby", &plain_path, None, false);
    convert("ruby", &dwarf_path, None, true);
    let (out_p, code_p) = run_ruby(&plain_path);
    let (out_d, code_d) = run_ruby(&dwarf_path);
    assert_eq!(out_p, &COWSAY_STDOUT[1..]);
    assert_eq!((out_p, code_p), (out_d, code_d));
}

/// Every other target accepts `--dwarf-line` and changes nothing but its comments.
/// Python, Perl, Bash, Java, Codon, Emacs Lisp, Vim9 script, awk, and jq write comment markers.
/// The first four add the trap trace to the standalone main, so they convert as libraries.
/// Running the programs is the Go and Ruby cases' business.
#[test]
fn dwarf_line_flag_changes_only_comments_in_other_targets() {
    for (target, module_name, comment) in [
        ("python", Some("cowsay"), "# "),
        ("perl", Some("cowsay"), "# "),
        ("bash", Some("cowsay"), "# "),
        ("java", Some("Cowsay"), "// "),
        ("codon", None, "# "),
        ("elisp", None, ";; "),
        ("vim9", None, "# "),
        ("awk", None, "# "),
        ("jq", None, "# "),
    ] {
        let dir = tempdir(target);
        let plain = convert(
            target,
            &dir.join(format!("plain.{target}")),
            module_name,
            false,
        );
        let dwarf = convert(
            target,
            &dir.join(format!("dwarf.{target}")),
            module_name,
            true,
        );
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
    }
}

/// `trap_trace.wat`, compiled with the DWARF line table the `wat` crate generates for it.
/// The table names the file `./trap_trace.wat`.
fn trap_trace_wasm(dir: &Path) -> PathBuf {
    let wat = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../dewasm-test-helper/fixtures/wat/trap_trace.wat");
    let text = std::fs::read_to_string(&wat).unwrap();
    let bytes = wat::Parser::new()
        .generate_dwarf(wat::GenerateDwarf::Lines)
        .parse_str(Some(Path::new("trap_trace.wat")), &text)
        .unwrap();
    let out = dir.join("trap_trace.wasm");
    std::fs::write(&out, bytes).unwrap();
    out
}

/// How a trap test program runs: through an interpreter, or built first.
enum Runner {
    Interpreter(PathBuf),
    Go,
    Java,
}

/// Build if needed and run `prog`, converted for `runner`, from `dir`.
fn run_trap_program(runner: &Runner, dir: &Path, prog: &str) -> Output {
    let build = |tool: PathBuf, args: &[&str]| {
        let r = Command::new(tool).args(args).current_dir(dir).output();
        let r = r.expect("spawn build");
        assert!(r.status.success(), "build failed: {r:?}");
    };
    let mut run = match runner {
        Runner::Interpreter(interpreter) => {
            let mut c = Command::new(interpreter);
            c.arg(prog);
            c
        }
        Runner::Go => {
            build(
                find_go().expect("go not found: see docs/testing.md"),
                &["build", "-o", "prog_bin", prog],
            );
            Command::new(dir.join("prog_bin"))
        }
        Runner::Java => {
            build(
                find_javac().expect("javac not found: see docs/testing.md"),
                &[prog],
            );
            let mut c = Command::new(find_java().expect("java not found: see docs/testing.md"));
            c.args(["-cp", ".", "Main"]);
            c
        }
    };
    run.current_dir(dir).output().expect("spawn program")
}

/// A standalone program converted with `--dwarf-line` prints a trap's frames at their source lines.
/// Without the flag it prints the `trap:` line alone.
/// Each program runs from its own directory under a relative path, as `ruby prog.rb` does.
/// Go joins a relative `//line` file name to the generated file's directory.
/// So its frames name `trap_trace.wat` under that directory instead of `./trap_trace.wat`.
#[test]
fn standalone_trap_prints_source_frames() {
    let interpreter = |found: Option<PathBuf>, name: &str| {
        Runner::Interpreter(
            found.unwrap_or_else(|| panic!("{name} not found: see docs/testing.md")),
        )
    };
    for (target, runner, function_prefix) in [
        ("ruby", interpreter(find_ruby(), "ruby >= 4.0"), "_"),
        ("python", interpreter(find_python(), "python3"), "_"),
        ("perl", interpreter(find_perl(), "perl"), "_"),
        ("bash", interpreter(find_bash5(), "bash >= 5"), "program_"),
        ("go", Runner::Go, ""),
        ("java", Runner::Java, ""),
    ] {
        for dwarf in [false, true] {
            // Java's program is always `Main.java`, so each one has a directory of its own.
            let dir = tempdir(&format!("trap-{target}-{dwarf}"));
            let wasm = trap_trace_wasm(&dir);
            let prog = match target {
                "java" => "Main.java".to_string(),
                _ => format!("prog.{target}"),
            };
            let out = dir.join(&prog);
            let mut args = vec![wasm.to_str().unwrap(), "-t", target, "-m", "standalone"];
            args.extend(["--function-names", "-o", out.to_str().unwrap()]);
            if dwarf {
                args.push("--dwarf-line");
            }
            let r = run_dewasm(&args);
            assert!(r.status.success(), "{target} convert failed: {r:?}");

            let run = run_trap_program(&runner, &dir, &prog);
            let file = match target {
                "go" => format!("{}/trap_trace.wat", go_source_dir(&run.stderr)),
                _ => "./trap_trace.wat".to_string(),
            };
            let mut expected = String::from("trap: integer divide by zero\n");
            if dwarf {
                for (function, line) in [("f0_divide", 6), ("f1_middle", 10), ("f2_start", 14)] {
                    expected += &format!("    at {function_prefix}{function} ({file}:{line})\n");
                }
            }
            assert_eq!(
                String::from_utf8_lossy(&run.stderr),
                expected,
                "{target} (dwarf={dwarf}) standard error"
            );
            assert_eq!(
                run.status.code(),
                Some(134),
                "{target} (dwarf={dwarf}) exit status"
            );
        }
    }
}

/// The directory a Go trace puts before `trap_trace.wat`, or an empty string without one.
/// The test then compares the rest of the trace exactly.
fn go_source_dir(stderr: &[u8]) -> String {
    let text = String::from_utf8_lossy(stderr);
    text.split_once(" (")
        .and_then(|(_, rest)| rest.split_once("/trap_trace.wat:"))
        .map_or_else(String::new, |(dir, _)| dir.to_string())
}
