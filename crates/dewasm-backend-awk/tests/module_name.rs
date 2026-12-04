//! The module-name policy for awk: a library name is one identifier, the prefix of every name.
//! awk has one namespace, so the name is used unchanged, case included.
//! An invalid name is a conversion-time error; standalone output uses the fixed prefix `main`.

use dewasm_backend::Mode;
use dewasm_backend_awk::{find_awk, AwkBackend};

const ADD_WAT: &str = r#"(module
  (func (export "add") (param i32 i32) (result i32) (i32.add (local.get 0) (local.get 1))))"#;

dewasm_test_helper::module_name_policy_suite!(
    backend: AwkBackend,
    wat: ADD_WAT,
    invalid: ["sqlite3-shell", "", "a.b", "3add", "_add"],
    error_contains: "invalid awk module name",
    standalone_markers: ["main_instantiate"],
);

/// The name keeps its case: `Sqlite3Shell_invoke` is the host's name for it.
#[test]
fn prefix_is_the_name_and_runs() {
    let source = convert("Sqlite3Shell", Mode::Library).expect("convert");
    let glue = "BEGIN {\n  Sqlite3Shell_instantiate(imports)\n  \
                a[1] = 2; a[2] = 3\n  print Sqlite3Shell_invoke(\"add\", a)\n}\n";
    let awk = find_awk().expect("mawk not found on PATH: see docs/testing.md");
    let path = dewasm_test_helper::write_temp_script(&format!("{source}\n{glue}"), "awk");
    let out =
        dewasm_test_helper::run_command(std::process::Command::new(awk).arg("-f").arg(path), "");
    assert!(
        out.status.success(),
        "awk failed: {}\n{}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout), "5\n");
}
