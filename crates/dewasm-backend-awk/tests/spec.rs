//! awk side of the shared specification harness: it converts modules with this backend.
//! Every module of a file goes into one program, under the module name `m<N>`.
//! An assertion is a call of a `H_ck` helper after the invocation it checks.
//! A result is compared by bit pattern, so a float is checked through `H__F32Bits`/`H__F64Bits`.
//!
//! The harness writes an invocation as the statements that fill its arguments,
//! the separator `\x1f`, the expression that calls it, `\x1f`, and the module name.
//!
//! The generic harness lives in `dewasm-test-helper`.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::process::Output;

use dewasm_backend::{Backend, Mode};
use dewasm_backend_awk::{awk_string, needs_import_hook, AwkBackend};
use dewasm_core::ir;
use dewasm_test_helper::BackendUnderTest;
use wast::core::{NanPattern, WastArgCore, WastRetCore};
use wast::{WastArg, WastRet};

/// Known assertion-level failures.
///
/// - `linking`: a module that imports a table or a memory does not convert.
///   An awk array has no reference that two modules could share, so the backend rejects them.
///   The harness does not link registered modules for awk, so it skips such a module.
///   Its writes into the table or memory of a registered module then never happen.
///   A later assertion against the registered module observes the out-of-date state.
/// - `multi-memory` (`linking0`, `load1`): the same state, left by a module of several memories.
///   The Bash list states the reason in full.
/// - `nan-bits`: awk cannot read or build the payload or the sign of a NaN.
///   `Rt_F32Bits`/`Rt_F64Bits` give the positive quiet NaN for each NaN.
///   `Rt_F32FromBits`/`Rt_F64FromBits` give the one NaN of awk for each NaN pattern.
///   So an argument, a constant, a load, or a reinterpret loses the payload and the sign.
///   So do `neg`, `abs`, and `copysign` of a NaN.
///   The counts are the ones of the Vim9 list, which has the same cause.
const EXPECTED_FAILURES: &[(&str, u32, &str)] = &[
    ("address", 2, "nan-bits"),
    ("conversions", 16, "nan-bits"),
    ("elem", 5, "linking"),
    ("f32_bitwise", 35, "nan-bits"),
    ("f64_bitwise", 35, "nan-bits"),
    ("float_exprs", 32, "nan-bits"),
    ("float_literals", 12, "nan-bits"),
    ("float_memory", 24, "nan-bits"),
    ("float_misc", 16, "nan-bits"),
    ("linking", 10, "linking"),
    ("linking0", 1, "multi-memory"),
    ("linking3", 2, "linking"),
    ("load1", 5, "multi-memory"),
    ("local_tee", 1, "nan-bits"),
];

pub struct AwkSpec;

impl BackendUnderTest for AwkSpec {
    fn name(&self) -> &'static str {
        "awk"
    }

    fn backend(&self) -> &'static (dyn Backend + Sync) {
        &AwkBackend
    }

    fn interpreter(&self) -> PathBuf {
        dewasm_backend_awk::find_awk().expect("mawk not found on PATH: see docs/testing.md")
    }

    fn run_bytes(&self, source: &str, args: &[&str], stdin: &[u8]) -> Output {
        let path = dewasm_test_helper::write_temp_script(source, "awk");
        dewasm_test_helper::run_command_bytes(
            std::process::Command::new(self.interpreter())
                .arg("-f")
                .arg(&path)
                .arg("--")
                .args(args),
            stdin,
        )
    }
}

/// The parts of an invocation: its statements, its expression, and its module name.
fn parts(call: &str) -> (&str, &str, &str) {
    let mut it = call.split('\x1f');
    let prep = it.next().unwrap_or("");
    let expr = it.next().unwrap_or("");
    let handle = it.next().unwrap_or("");
    (prep, expr, handle)
}

impl dewasm_test_helper::SpecBackend for AwkSpec {
    fn expected_failures(&self) -> &'static [(&'static str, u32, &'static str)] {
        EXPECTED_FAILURES
    }

    fn curated_files(&self) -> Option<&'static [&'static str]> {
        None
    }

    fn seed_units(&self) -> &'static [&'static str] {
        &[
            "rt/F32Bits",
            "rt/F64Bits",
            "rt/F32FromBits",
            "rt/F64FromBits",
            "rt/IsNan",
        ]
    }

    /// The module's functions; the hook a module that imports functions calls answers nothing.
    fn generate(
        &self,
        module: &ir::Module,
        counter: u32,
    ) -> anyhow::Result<dewasm_test_helper::Converted> {
        let handle = format!("m{counter}");
        let mut source =
            dewasm_backend_awk::generate_inner(module, &handle, Mode::Library, false, false)?;
        if needs_import_hook(module) {
            let _ = writeln!(
                source,
                "function {handle}_import(m, n, a) {{\n  return 0\n}}"
            );
        }
        Ok(dewasm_test_helper::Converted {
            source,
            handle,
            units: BTreeSet::new(),
        })
    }

    fn emit_instantiate(
        &self,
        script: &mut String,
        decls: &mut String,
        conv: &dewasm_test_helper::Converted,
        _var_id: u32,
        _registered: &[(String, String)],
    ) -> String {
        decls.push_str(&conv.source);
        // A trap while instantiating a plain module directive stops the file.
        let _ = writeln!(
            script,
            "  if (!{}_instantiate(H_im)) {{\n    print \"toplevel instantiate failed: \" DEWASM_MSG\n    exit 1\n  }}",
            conv.handle
        );
        conv.handle.clone()
    }

    fn instantiate_call(
        &self,
        _script: &mut String,
        decls: &mut String,
        conv: &dewasm_test_helper::Converted,
        _registered: &[(String, String)],
    ) -> String {
        decls.push_str(&conv.source);
        format!("\x1f{}_instantiate(H_im)\x1f{}", conv.handle, conv.handle)
    }

    fn invoke(&self, var: &str, name: &str, args: &[WastArg<'_>]) -> Result<String, String> {
        let mut prep = String::from("split(\"\", H_a)");
        for (k, arg) in args.iter().enumerate() {
            let _ = write!(prep, "; H_a[{}] = {}", k + 1, arg_awk(arg)?);
        }
        Ok(format!(
            "{prep}\x1f{var}_invoke({}, H_a)\x1f{var}",
            awk_string(name.as_bytes())
        ))
    }

    fn global_get(&self, var: &str, global: &str) -> String {
        format!(
            "\x1f{var}_global({})\x1f{var}",
            awk_string(global.as_bytes())
        )
    }

    fn emit_check(
        &self,
        script: &mut String,
        desc: &str,
        call: &str,
        results: &[WastRet<'_>],
    ) -> Result<(), String> {
        let (prep, expr, handle) = parts(call);
        let checks = match results {
            [] => "1".to_string(),
            [r] => ret_check("H_r", r)?,
            rs => {
                let mut parts = Vec::new();
                for (i, r) in rs.iter().enumerate() {
                    parts.push(ret_check(&format!("{handle}_results[{}]", i + 1), r)?);
                }
                parts.join(" && ")
            }
        };
        let _ = writeln!(
            script,
            "  {prep}\n  H_r = {expr}\n  H_ck({}, ({checks}), H_r)",
            awk_string(desc.as_bytes())
        );
        Ok(())
    }

    fn emit_check_trap(&self, script: &mut String, desc: &str, call: &str, message: &str) {
        let (prep, expr, _) = parts(call);
        let _ = writeln!(
            script,
            "  {prep}\n  {expr}\n  H_ckt({}, {})",
            awk_string(desc.as_bytes()),
            awk_string(message.as_bytes())
        );
    }

    fn emit_check_exhaust(&self, script: &mut String, desc: &str, call: &str) {
        self.emit_check_trap(script, desc, call, "call stack exhausted");
    }

    fn emit_bare_invoke(&self, script: &mut String, desc: &str, call: &str) {
        let (prep, expr, _) = parts(call);
        let _ = writeln!(
            script,
            "  {prep}\n  H_r = {expr}\n  H_ck({}, 1, H_r)",
            awk_string(desc.as_bytes())
        );
    }

    fn assemble(
        &self,
        units: &BTreeSet<String>,
        decls: &str,
        body: &str,
    ) -> anyhow::Result<String> {
        let mut script = dewasm_backend_awk::runtime(units, "H")?;
        script.push_str(PREAMBLE);
        script.push_str(decls);
        script.push_str("\nBEGIN {\n  H__Init()\n  split(\"\", H_im)\n  H_im[\"spectest\"] = 1\n");
        script.push_str(body);
        script.push_str(POSTAMBLE);
        Ok(script)
    }
}

fn arg_awk(arg: &WastArg<'_>) -> Result<String, String> {
    match arg {
        WastArg::Core(WastArgCore::I32(v)) => Ok((*v as u32).to_string()),
        WastArg::Core(WastArgCore::I64(v)) => Ok(format!("\"{}\"", *v as u64)),
        WastArg::Core(WastArgCore::F32(f)) => Ok(format!("H__F32FromBits({})", f.bits)),
        WastArg::Core(WastArgCore::F64(f)) => Ok(format!(
            "H__F64FromBits({}, {})",
            f.bits & 0xffff_ffff,
            f.bits >> 32
        )),
        WastArg::Core(WastArgCore::V128(_)) => Err("simd".to_string()),
        WastArg::Core(_) => Err("reference-types".to_string()),
        _ => Err("component-model".to_string()),
    }
}

/// A check of the result `r` against an expected value, by bit pattern for floats.
/// Every NaN this backend makes is the positive quiet one, so a NaN pattern is a NaN test.
fn ret_check(r: &str, ret: &WastRet<'_>) -> Result<String, String> {
    match ret {
        WastRet::Core(WastRetCore::I32(v)) => Ok(format!("{r} == {}", *v as u32)),
        WastRet::Core(WastRetCore::I64(v)) => Ok(format!("{r} \"\" == \"{}\"", *v as u64)),
        WastRet::Core(WastRetCore::F32(pattern)) => Ok(match pattern {
            NanPattern::CanonicalNan | NanPattern::ArithmeticNan => format!("H__IsNan({r})"),
            NanPattern::Value(f) => format!("H__F32Bits({r}) == {}", f.bits),
        }),
        WastRet::Core(WastRetCore::F64(pattern)) => Ok(match pattern {
            NanPattern::CanonicalNan | NanPattern::ArithmeticNan => format!("H__IsNan({r})"),
            NanPattern::Value(f) => format!(
                "(H__F64Bits({r}) == {} && H__H == {})",
                f.bits & 0xffff_ffff,
                f.bits >> 32
            ),
        }),
        WastRet::Core(WastRetCore::V128(_)) => Err("simd".to_string()),
        WastRet::Core(WastRetCore::Either(_)) => Err("either-results".to_string()),
        WastRet::Core(_) => Err("reference-types".to_string()),
        _ => Err("component-model".to_string()),
    }
}

const PREAMBLE: &str = r#"
function H_ck(desc, ok, got) {
  if (DEWASM_TRAP) {
    H_fail++
    print "FAIL(trap " DEWASM_MSG "): " desc
  } else if (ok) {
    H_pass++
  } else {
    H_fail++
    print "FAIL: " desc " (got " got ")"
  }
}

# A trap message matches when either message contains the other.
function H_ckt(desc, want,  got) {
  got = DEWASM_MSG
  if (DEWASM_TRAP != 1) {
    H_fail++
    print "FAIL(no trap, want " want "): " desc
  } else if (index(got, want) || index(want, got)) {
    H_pass++
  } else {
    H_fail++
    print "FAIL(trap " got ", want " want "): " desc
  }
}

"#;

const POSTAMBLE: &str = r#"
  print "RESULT pass=" (H_pass + 0) " fail=" (H_fail + 0)
  exit 0
}
"#;

dewasm_test_helper::spec_suite!(AwkSpec);
