//! Vim9 script side of the shared specification harness: it converts modules with this backend.
//! Each module is a script of its own, which the test script imports under the name `M<N>`.
//! An assertion is a call of a `Ck` helper on a lambda.
//! A result is compared by bit pattern, so a float is checked through `Rt_F32Bits`/`Rt_F64Bits`.
//!
//! The generic harness lives in `dewasm-test-helper`.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::process::Output;

use dewasm_backend::Backend;
use dewasm_backend_vim9::{vim_string, Vim9Backend, VIM_ARGS};
use dewasm_core::ir;
use dewasm_test_helper::BackendUnderTest;
use wast::core::{NanPattern, WastArgCore, WastRetCore};
use wast::{WastArg, WastRet};

/// Known assertion-level failures.
///
/// - `import-limits` and `multi-memory`: the same entries, with the same counts, as the Bash list.
///   `Rt_Import` checks the kind of an import, not its signature, mutability, or limits.
///   The `multi-memory` ones are state a module that never converts leaves out of date.
///   The Bash list states both reasons in full.
/// - `nan-bits`: Vim cannot read or build the payload or the sign of a NaN.
///   `Rt_F32Bits`/`Rt_F64Bits` give the positive quiet NaN for each NaN.
///   `Rt_F32FromBits`/`Rt_F64FromBits` give Vim's one NaN for each NaN pattern.
///   So an argument, a constant, a load, or a reinterpret loses the payload and the sign.
///   So do `neg`, `abs`, and `copysign` of a NaN.
///   Each entry counts the assertions whose operand or result is such a NaN, and no other.
const EXPECTED_FAILURES: &[(&str, u32, &str)] = &[
    ("address", 2, "nan-bits"),
    ("conversions", 16, "nan-bits"),
    ("f32_bitwise", 35, "nan-bits"),
    ("f64_bitwise", 35, "nan-bits"),
    ("float_exprs", 32, "nan-bits"),
    ("float_literals", 12, "nan-bits"),
    ("float_memory", 24, "nan-bits"),
    ("float_misc", 16, "nan-bits"),
    ("imports", 28, "import-limits"),
    ("imports2", 2, "import-limits"),
    ("linking", 4, "import-limits"),
    ("linking0", 1, "multi-memory"),
    ("load1", 5, "multi-memory"),
    ("local_tee", 1, "nan-bits"),
];

pub struct Vim9Spec;

impl BackendUnderTest for Vim9Spec {
    fn name(&self) -> &'static str {
        "vim9"
    }

    fn backend(&self) -> &'static (dyn Backend + Sync) {
        &Vim9Backend
    }

    fn interpreter(&self) -> PathBuf {
        dewasm_backend_vim9::find_vim().expect("vim >= 9.1 not found on PATH: see docs/testing.md")
    }

    fn run_bytes(&self, source: &str, args: &[&str], stdin: &[u8]) -> Output {
        let path = dewasm_test_helper::write_temp_script(source, "vim");
        dewasm_test_helper::run_command_bytes(
            std::process::Command::new(self.interpreter())
                .args(VIM_ARGS)
                .arg(&path)
                .arg("--")
                .args(args),
            stdin,
        )
    }
}

impl dewasm_test_helper::SpecBackend for Vim9Spec {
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
        ]
    }

    /// The module becomes a script file of its own; the test script imports it.
    fn generate(
        &self,
        module: &ir::Module,
        counter: u32,
    ) -> anyhow::Result<dewasm_test_helper::Converted> {
        let source = dewasm_backend_vim9::generate_inner(module, false, &BTreeSet::new(), false)?;
        let path = dewasm_test_helper::write_temp_script(&source, "vim");
        let handle = format!("M{counter}");
        Ok(dewasm_test_helper::Converted {
            source: format!(
                "import {} as {handle}\n",
                vim_string(&path.to_string_lossy())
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
        _decls: &mut String,
        conv: &dewasm_test_helper::Converted,
        _var_id: u32,
        registered: &[(String, String)],
    ) -> String {
        script.push_str(&conv.source);
        // A trap while instantiating a plain module directive stops the file.
        let _ = writeln!(
            script,
            "try\n  {}.Instantiate({})\ncatch\n  \
             Out('toplevel instantiate failed: ' .. v:exception)\n  cquit 1\nendtry",
            conv.handle,
            imports(registered)
        );
        conv.handle.clone()
    }

    fn instantiate_call(
        &self,
        script: &mut String,
        _decls: &mut String,
        conv: &dewasm_test_helper::Converted,
        registered: &[(String, String)],
    ) -> String {
        script.push_str(&conv.source);
        format!("{}.Instantiate({})", conv.handle, imports(registered))
    }

    fn invoke(&self, var: &str, name: &str, args: &[WastArg<'_>]) -> Result<String, String> {
        let mut parts = vec![vim_string(name)];
        for arg in args {
            parts.push(arg_vim(arg)?);
        }
        Ok(format!("{var}.Invoke({})", parts.join(", ")))
    }

    fn global_get(&self, var: &str, global: &str) -> String {
        format!("{var}.GlobalGet({})", vim_string(global))
    }

    fn emit_check(
        &self,
        script: &mut String,
        desc: &str,
        call: &str,
        results: &[WastRet<'_>],
    ) -> Result<(), String> {
        let checks = match results {
            [] => "true".to_string(),
            [r] => ret_check("r", r)?,
            rs => {
                let mut parts = vec![format!("len(r) == {}", rs.len())];
                for (i, r) in rs.iter().enumerate() {
                    parts.push(ret_check(&format!("r[{i}]"), r)?);
                }
                parts.join(" && ")
            }
        };
        let _ = writeln!(
            script,
            "Ck({}, () => {call}, (r) => {checks})",
            vim_string(desc)
        );
        Ok(())
    }

    fn emit_check_trap(&self, script: &mut String, desc: &str, call: &str, message: &str) {
        let _ = writeln!(
            script,
            "Ckt({}, () => {call}, {})",
            vim_string(desc),
            vim_string(message)
        );
    }

    fn emit_check_exhaust(&self, script: &mut String, desc: &str, call: &str) {
        let _ = writeln!(
            script,
            "Ckt({}, () => {call}, 'call stack exhausted')",
            vim_string(desc)
        );
    }

    fn emit_bare_invoke(&self, script: &mut String, desc: &str, call: &str) {
        let _ = writeln!(
            script,
            "Ck({}, () => {call}, (_) => true)",
            vim_string(desc)
        );
    }

    fn emit_check_unlinkable(&self, script: &mut String, desc: &str, call: &str) {
        let _ = writeln!(script, "Ckl({}, () => {call})", vim_string(desc));
    }

    fn assemble(
        &self,
        units: &BTreeSet<String>,
        _decls: &str,
        body: &str,
    ) -> anyhow::Result<String> {
        let mut script = String::from("vim9script\n");
        script.push_str(&dewasm_backend_vim9::runtime(units)?);
        script.push_str(PREAMBLE);
        script.push_str(body);
        script.push_str(POSTAMBLE);
        Ok(script)
    }
}

/// The imports of an instantiation.
/// They always hold the `spectest` host module.
/// They also hold each `register`ed module, by its export function.
fn imports(registered: &[(String, String)]) -> String {
    let mut entries = vec!["['spectest']: SpecExport".to_string()];
    for (name, handle) in registered {
        entries.push(format!("[{}]: {handle}.Export", vim_string(name)));
    }
    format!("{{{}}}", entries.join(", "))
}

/// A signed word as a Vim literal.
fn word(v: i64) -> String {
    if v == i64::MIN {
        "v:numbermin".to_string()
    } else {
        v.to_string()
    }
}

fn arg_vim(arg: &WastArg<'_>) -> Result<String, String> {
    match arg {
        WastArg::Core(WastArgCore::I32(v)) => Ok((*v as u32).to_string()),
        WastArg::Core(WastArgCore::I64(v)) => Ok(word(*v)),
        WastArg::Core(WastArgCore::F32(f)) => Ok(format!("Rt_F32FromBits({})", f.bits)),
        WastArg::Core(WastArgCore::F64(f)) => {
            Ok(format!("Rt_F64FromBits({})", word(f.bits as i64)))
        }
        WastArg::Core(WastArgCore::V128(_)) => Err("simd".to_string()),
        WastArg::Core(_) => Err("reference-types".to_string()),
        _ => Err("component-model".to_string()),
    }
}

/// A check of the result `r` against an expected value, by bit pattern for floats.
fn ret_check(r: &str, ret: &WastRet<'_>) -> Result<String, String> {
    match ret {
        WastRet::Core(WastRetCore::I32(v)) => Ok(format!("{r} == {}", *v as u32)),
        WastRet::Core(WastRetCore::I64(v)) => Ok(format!("{r} == {}", word(*v))),
        WastRet::Core(WastRetCore::F32(pattern)) => Ok(match pattern {
            NanPattern::CanonicalNan => {
                format!("and(Rt_F32Bits({r}), 0x7fffffff) == 0x7fc00000")
            }
            NanPattern::ArithmeticNan => {
                format!("and(Rt_F32Bits({r}), 0x7fc00000) == 0x7fc00000")
            }
            NanPattern::Value(f) => format!("Rt_F32Bits({r}) == {}", f.bits),
        }),
        WastRet::Core(WastRetCore::F64(pattern)) => Ok(match pattern {
            NanPattern::CanonicalNan => {
                format!("and(Rt_F64Bits({r}), 0x7fffffffffffffff) == 0x7ff8000000000000")
            }
            NanPattern::ArithmeticNan => {
                format!("and(Rt_F64Bits({r}), 0x7ff8000000000000) == 0x7ff8000000000000")
            }
            NanPattern::Value(f) => format!("Rt_F64Bits({r}) == {}", word(f.bits as i64)),
        }),
        WastRet::Core(WastRetCore::V128(_)) => Err("simd".to_string()),
        WastRet::Core(WastRetCore::Either(_)) => Err("either-results".to_string()),
        WastRet::Core(_) => Err("reference-types".to_string()),
        _ => Err("component-model".to_string()),
    }
}

const PREAMBLE: &str = r#"
var pass = 0
var fail = 0

def Out(line: string)
  writefile([line], '/dev/stdout', 'a')
enddef

def Ck(desc: string, Thunk: func, Pred: func)
  try
    var r = Thunk()
    if Pred(r)
      pass += 1
    else
      fail += 1
      Out('FAIL: ' .. desc .. ' (got ' .. string(r) .. ')')
    endif
  catch
    fail += 1
    Out('FAIL(error ' .. v:exception .. '): ' .. desc)
  endtry
enddef

# A trap message matches when either message contains the other.
def Ckt(desc: string, Thunk: func, want: string)
  try
    Thunk()
    fail += 1
    Out('FAIL(no trap, want ' .. want .. '): ' .. desc)
  catch /^wasm trap: /
    var got = v:exception[11 :]
    if stridx(got, want) >= 0 || stridx(want, got) >= 0
      pass += 1
    else
      fail += 1
      Out('FAIL(trap ' .. got .. ', want ' .. want .. '): ' .. desc)
    endif
  catch
    fail += 1
    Out('FAIL(error ' .. v:exception .. ', want trap ' .. want .. '): ' .. desc)
  endtry
enddef

# Upstream's wording of a link error never matches ours, so only the exception's kind counts.
def Ckl(desc: string, Thunk: func)
  try
    Thunk()
    fail += 1
    Out('FAIL(linked, want unlinkable): ' .. desc)
  catch /^wasm link error: /
    pass += 1
  catch
    fail += 1
    Out('FAIL(error ' .. v:exception .. ', want unlinkable): ' .. desc)
  endtry
enddef

# The `spectest` host module: f32 666.6 is the double 666.5999755859375.
var spectest_globals: dict<any> = {
  global_i32: [666],
  global_i64: [666],
  global_f32: [666.5999755859375],
  global_f64: [666.6],
}
var spectest_mem: dict<any> = {data: repeat(0z00, 65536), max: 2}
var spectest_table: list<any> = repeat([null], 10)

def SpecPrint(...args: list<any>)
enddef

def SpecExport(name: string): any
  if name =~# '^print'
    return SpecPrint
  elseif has_key(spectest_globals, name)
    return spectest_globals[name]
  elseif name == 'memory'
    return spectest_mem
  elseif name == 'table'
    return spectest_table
  endif
  return null
enddef

"#;

const POSTAMBLE: &str = r#"
Out('RESULT pass=' .. pass .. ' fail=' .. fail)
cquit 0
"#;

dewasm_test_helper::spec_suite!(Vim9Spec);
