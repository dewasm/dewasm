//! jq side of the shared specification harness: it converts modules with this backend.
//! Each module is a jq module of its own, which the test program imports under the name `m<N>`.
//! The test program threads one world through every directive.
//! The harness state sits in `.[5]`: the counts, the failure lines, the instances, and the names.
//! A result is compared by bit pattern, so a float is checked through `rt_f32bits`/`rt_f64bits`.
//!
//! The generic harness lives in `dewasm-test-helper`.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::process::Output;

use dewasm_backend::Backend;
use dewasm_backend_jq::{jq_string, JqBackend};
use dewasm_core::ir;
use dewasm_test_helper::BackendUnderTest;
use wast::core::{NanPattern, WastArgCore, WastRetCore};
use wast::{WastArg, WastRet};

/// Known assertion-level failures.
///
/// - `multi-memory` (`linking0`, `load1`): the same entries, with the same counts, as the Bash list.
///   A module that never converts leaves the state of a registered module out of date.
///   The Bash list states the reason in full.
/// - `nan-bits`: jq can neither read nor build the payload or the sign of a NaN.
///   `rt_f32bits`/`rt_f64bits` give the positive quiet NaN for each NaN.
///   `rt_f32frombits`/`rt_f64frombits` give jq's one NaN for each NaN pattern.
///   So an argument, a constant, a load, or a reinterpret loses the payload and the sign.
///   So do `neg`, `abs`, and `copysign` of a NaN.
///   The counts are the Vim9 script list's, whose numbers have the same limit.
const EXPECTED_FAILURES: &[(&str, u32, &str)] = &[
    ("address", 2, "nan-bits"),
    ("conversions", 16, "nan-bits"),
    ("f32_bitwise", 35, "nan-bits"),
    ("f64_bitwise", 35, "nan-bits"),
    ("float_exprs", 32, "nan-bits"),
    ("float_literals", 12, "nan-bits"),
    ("float_memory", 24, "nan-bits"),
    ("float_misc", 16, "nan-bits"),
    ("linking0", 1, "multi-memory"),
    ("load1", 5, "multi-memory"),
    ("local_tee", 1, "nan-bits"),
];

pub struct JqSpec;

impl BackendUnderTest for JqSpec {
    fn name(&self) -> &'static str {
        "jq"
    }

    fn backend(&self) -> &'static (dyn Backend + Sync) {
        &JqBackend
    }

    fn interpreter(&self) -> PathBuf {
        dewasm_backend_jq::find_jq().expect("jq >= 1.8 not found on PATH: see docs/testing.md")
    }

    fn run_bytes(&self, source: &str, args: &[&str], stdin: &[u8]) -> Output {
        let path = dewasm_test_helper::write_temp_script(source, "jq");
        dewasm_test_helper::run_command_bytes(
            std::process::Command::new(self.interpreter())
                .args(["-n", "-r", "-f"])
                .arg(&path)
                .arg("--args")
                .arg("--")
                .args(args),
            stdin,
        )
    }
}

impl dewasm_test_helper::SpecBackend for JqSpec {
    fn expected_failures(&self) -> &'static [(&'static str, u32, &'static str)] {
        EXPECTED_FAILURES
    }

    fn curated_files(&self) -> Option<&'static [&'static str]> {
        None
    }

    fn seed_units(&self) -> &'static [&'static str] {
        &[
            "rt/f32bits",
            "rt/f64bits",
            "rt/f32frombits",
            "rt/f64frombits",
        ]
    }

    /// The module becomes a jq module of its own; the test program imports it.
    fn generate(
        &self,
        module: &ir::Module,
        counter: u32,
    ) -> anyhow::Result<dewasm_test_helper::Converted> {
        let handle = format!("m{counter}");
        let source =
            dewasm_backend_jq::generate_inner(module, &handle, false, &BTreeSet::new(), false)?;
        let path = dewasm_test_helper::write_temp_script(&source, "jq");
        let dir = path
            .parent()
            .expect("a directory")
            .to_string_lossy()
            .to_string();
        let stem = path
            .file_stem()
            .expect("a name")
            .to_string_lossy()
            .to_string();
        Ok(dewasm_test_helper::Converted {
            source: format!(
                "import {} as {handle} {{search: {}}};\n",
                jq_string(&stem),
                jq_string(&dir)
            ),
            handle,
            units: BTreeSet::new(),
        })
    }

    fn supports_registered_imports(&self) -> bool {
        true
    }

    fn emit_instantiate(
        &self,
        script: &mut String,
        decls: &mut String,
        conv: &dewasm_test_helper::Converted,
        _var_id: u32,
        registered: &[(String, String)],
    ) -> String {
        decls.push_str(&conv.source);
        let h = &conv.handle;
        let _ = writeln!(
            script,
            "{} | . as $w | try ({h}::instantiate(glue) | setpath([5, \"inst\", \"{h}\"]; .[1]) | ok) \
             catch err($w; \"instantiate {h}\")",
            set_registered(registered)
        );
        h.clone()
    }

    fn instantiate_call(
        &self,
        _script: &mut String,
        decls: &mut String,
        conv: &dewasm_test_helper::Converted,
        registered: &[(String, String)],
    ) -> String {
        decls.push_str(&conv.source);
        format!(
            "{} | {}::instantiate(glue)",
            set_registered(registered),
            conv.handle
        )
    }

    fn invoke(&self, var: &str, name: &str, args: &[WastArg<'_>]) -> Result<String, String> {
        let mut parts = Vec::new();
        for arg in args {
            parts.push(arg_jq(arg)?);
        }
        Ok(format!(
            "setpath([1]; [{}]) | {var}::invoke(.[5].inst.{var}; {}; glue)",
            parts.join(", "),
            jq_string(name)
        ))
    }

    fn global_get(&self, var: &str, global: &str) -> String {
        format!(
            "setpath([1]; [{var}::global_get(.[5].inst.{var}; {})])",
            jq_string(global)
        )
    }

    fn emit_check(
        &self,
        script: &mut String,
        desc: &str,
        call: &str,
        results: &[WastRet<'_>],
    ) -> Result<(), String> {
        let mut parts = vec![format!("($r | length) == {}", results.len())];
        for (i, r) in results.iter().enumerate() {
            parts.push(ret_check(&format!("$r[{i}]"), r)?);
        }
        let d = jq_string(desc);
        let _ = writeln!(
            script,
            ". as $w | try ({call} | .[1] as $r | if {} then ok \
             else bad(\"FAIL: \\({d}) (got \\($r | tojson))\") end) catch err($w; {d})",
            parts.join(" and ")
        );
        Ok(())
    }

    fn emit_check_trap(&self, script: &mut String, desc: &str, call: &str, message: &str) {
        let d = jq_string(desc);
        let m = jq_string(message);
        let _ = writeln!(
            script,
            ". as $w | try ({call} | bad(\"FAIL(no trap, want \\({m})): \\({d})\")) \
             catch trapck($w; {d}; {m})"
        );
    }

    fn emit_check_exhaust(&self, script: &mut String, desc: &str, call: &str) {
        self.emit_check_trap(script, desc, call, "call stack exhausted");
    }

    fn emit_bare_invoke(&self, script: &mut String, desc: &str, call: &str) {
        let d = jq_string(desc);
        let _ = writeln!(script, ". as $w | try ({call} | ok) catch err($w; {d})");
    }

    fn emit_check_unlinkable(&self, script: &mut String, desc: &str, call: &str) {
        let d = jq_string(desc);
        let _ = writeln!(
            script,
            ". as $w | try ({call} | bad(\"FAIL(linked): \\({d})\")) catch linkck($w; {d})"
        );
    }

    fn assemble(
        &self,
        units: &BTreeSet<String>,
        decls: &str,
        body: &str,
    ) -> anyhow::Result<String> {
        let mut script = String::new();
        script.push_str(decls);
        let handles: Vec<&str> = decls
            .lines()
            .filter_map(|l| l.rsplit_once(" as ").map(|(_, rest)| rest))
            .filter_map(|rest| rest.split_whitespace().next())
            .collect();
        script.push_str(&dewasm_backend_jq::runtime(units)?);
        script.push_str(PREAMBLE);
        script.push_str(&glue(&handles));
        // jq refuses more than 4095 local definitions in one, and each call argument is one.
        // Its parser also refuses a very long pipeline, so the steps go in groups.
        let lines: Vec<&str> = body.lines().collect();
        let mut chunks = Vec::new();
        for (k, chunk) in lines.chunks(50).enumerate() {
            let _ = writeln!(script, "def step{k}:\n  {};", chunk.join("\n| "));
            chunks.push(format!("step{k}"));
        }
        script.push_str("\nworld0");
        for c in chunks {
            let _ = write!(script, " | {c}");
        }
        script.push_str("\n| (.[5].log[], \"RESULT pass=\\(.[5].pass) fail=\\(.[5].fail)\")\n");
        Ok(script)
    }
}

/// The step that records the `register`ed names a module about to be instantiated imports from.
fn set_registered(registered: &[(String, String)]) -> String {
    let entries: Vec<String> = registered
        .iter()
        .map(|(name, var)| format!("{}: \"{var}\"", jq_string(name)))
        .collect();
    format!("setpath([5, \"reg\"]; {{{}}})", entries.join(", "))
}

/// The glue: it answers the requests every instance makes in `.[4]`.
/// A `register`ed name resolves to the instance under it when the importer is instantiated.
/// A call goes to the module that made the instance its reference names.
fn glue(handles: &[&str]) -> String {
    let mut export = String::from("setpath([1]; null)");
    let mut call = String::from("error(\"no module \\($c)\")");
    for h in handles.iter().rev() {
        export = format!("if $a == \"{h}\" then {h}::export_of($h; $q.name) else {export} end");
        call = format!("if $c == \"{h}\" then {h}::call(glue) else {call} end");
    }
    format!(
        r#"
def glue:
  .[4] as $q
  | if $q.op == "resolve" then
      if $q.module == "spectest" then setpath([1]; spectest_export($q.name))
      else
        .[5].reg[$q.module] as $a
        | if $a == null or .[5].inst[$a] == null then setpath([1]; null)
          else .[5].inst[$a] as $h | {export}
          end
      end
    elif $q.ref[0] == "spectest" then setpath([1]; [])
    else .[$q.ref[0]].code as $c | {call}
    end;
"#
    )
}

const PREAMBLE: &str = r#"
# The spectest host module: its memory, table, and globals sit in slots 8 to 15.
def world0:
  [0, null, null, {}, null, {"pass": 0, "fail": 0, "log": [], "inst": {}, "reg": {}}, null, null,
   [range(0; 16384) | 0], 2, [range(0; 10) | null], 20,
   666, [0, 666], 666.5999755859375, 666.6];

def spectest_export($name):
  if $name == "memory" then {"kind": "memory", "slot": 8}
  elif $name == "table" then {"kind": "table", "slot": 10}
  elif $name == "global_i32" then {"kind": "global", "slot": 12, "type": "i32", "mut": false}
  elif $name == "global_i64" then {"kind": "global", "slot": 13, "type": "i64", "mut": false}
  elif $name == "global_f32" then {"kind": "global", "slot": 14, "type": "f32", "mut": false}
  elif $name == "global_f64" then {"kind": "global", "slot": 15, "type": "f64", "mut": false}
  else
    {"print": "->", "print_i32": "i32->", "print_i64": "i64->", "print_f32": "f32->",
     "print_f64": "f64->", "print_i32_f32": "i32,f32->", "print_f64_f64": "f64,f64->"}[$name]
    | if . == null then null else {"kind": "func", "type": ., "ref": ["spectest", $name]} end
  end;

def ok: setpath([5, "pass"]; .[5].pass + 1);

def bad($line): setpath([5, "fail"]; .[5].fail + 1) | setpath([5, "log", (.[5].log | length)]; $line);

# A failure that raised: the world comes from the error when it carries one.
def err($w; $desc):
  . as $e
  | (if $e | type == "object" and has("world") and .world != null then $e.world else $w end)
  | bad("FAIL(error \(if $e | type == "object" then $e.msg else $e end)): \($desc)");

# A trap message matches when either message contains the other.
def trapck($w; $desc; $want):
  . as $e
  | if $e | type == "object" and .wasm == "trap" then
      $e.world
      | if ($e.msg | contains($want)) or ($want | contains($e.msg)) then ok
        else bad("FAIL(trap \($e.msg), want \($want)): \($desc)")
        end
    else $w | bad("FAIL(error \($e | tojson), want \($want)): \($desc)")
    end;

def linkck($w; $desc):
  . as $e
  | if $e | type == "object" and .wasm == "link" then (if $e.world != null then $e.world else $w end) | ok
    elif $e | type == "object" and .wasm == "trap" then $e.world | bad("FAIL(trap \($e.msg)): \($desc)")
    else $w | bad("FAIL(error \($e | tojson)): \($desc)")
    end;
"#;

fn f64_arg(bits: u64) -> String {
    format!(
        "([{}, {}] | rt_f64frombits)",
        bits >> 32,
        bits & 0xffff_ffff
    )
}

fn arg_jq(arg: &WastArg<'_>) -> Result<String, String> {
    match arg {
        WastArg::Core(WastArgCore::I32(v)) => Ok((*v as u32).to_string()),
        WastArg::Core(WastArgCore::I64(v)) => {
            let v = *v as u64;
            Ok(format!("[{}, {}]", v >> 32, v & 0xffff_ffff))
        }
        WastArg::Core(WastArgCore::F32(f)) => Ok(format!("({} | rt_f32frombits)", f.bits)),
        WastArg::Core(WastArgCore::F64(f)) => Ok(f64_arg(f.bits)),
        WastArg::Core(WastArgCore::V128(_)) => Err("simd".to_string()),
        WastArg::Core(_) => Err("reference-types".to_string()),
        _ => Err("component-model".to_string()),
    }
}

/// A check of the result `r` against an expected value, by bit pattern for floats.
fn ret_check(r: &str, ret: &WastRet<'_>) -> Result<String, String> {
    match ret {
        WastRet::Core(WastRetCore::I32(v)) => Ok(format!("{r} == {}", *v as u32)),
        WastRet::Core(WastRetCore::I64(v)) => {
            let v = *v as u64;
            Ok(format!("{r} == [{}, {}]", v >> 32, v & 0xffff_ffff))
        }
        WastRet::Core(WastRetCore::F32(pattern)) => Ok(match pattern {
            NanPattern::CanonicalNan | NanPattern::ArithmeticNan => format!("({r} | isnan)"),
            NanPattern::Value(f) => format!("({r} | rt_f32bits) == {}", f.bits),
        }),
        WastRet::Core(WastRetCore::F64(pattern)) => Ok(match pattern {
            NanPattern::CanonicalNan | NanPattern::ArithmeticNan => format!("({r} | isnan)"),
            NanPattern::Value(f) => format!(
                "({r} | rt_f64bits) == [{}, {}]",
                f.bits >> 32,
                f.bits & 0xffff_ffff
            ),
        }),
        WastRet::Core(WastRetCore::V128(_)) => Err("simd".to_string()),
        WastRet::Core(WastRetCore::Either(_)) => Err("either-results".to_string()),
        WastRet::Core(_) => Err("reference-types".to_string()),
        _ => Err("component-model".to_string()),
    }
}

dewasm_test_helper::spec_suite!(JqSpec);
