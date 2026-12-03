//! Emacs Lisp side of the shared specification harness: it converts modules with this backend.
//! It phrases assertions as calls of the `ck` helpers on thunks.
//! A result is compared by bit pattern, so a float is checked through `Rt-f32-bits`/`Rt-f64-bits`.
//! It runs the script with `emacs --batch`.
//!
//! The generic harness lives in `dewasm-test-helper`.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::process::Output;

use dewasm_backend::{Backend, RuntimeLinkage};
use dewasm_backend_elisp::{elisp_string, ElispBackend};
use dewasm_core::ir;
use dewasm_test_helper::BackendUnderTest;
use wast::core::{NanPattern, WastArgCore, WastRetCore};
use wast::{WastArg, WastRet};

/// The prefix of the one runtime every module of a script shares.
const RT: &str = "dewasm-rt";

/// Known assertion-level failures.
///
/// - `import-limits` and `multi-memory`: the same entries, with the same counts, as the Bash list.
///   `Rt-import` checks the kind of an import, not its signature, mutability, or limits.
///   The `multi-memory` ones are state a module that never converts leaves out of date.
///   The Bash list states both reasons in full.
/// - `signaling-nan`: Emacs holds no signaling NaN.
///   Its reader sets the quiet bit of every NaN it builds, and no operation clears it.
///   So a signaling NaN argument, constant, load, or reinterpret arrives quiet.
///   Each entry counts the assertions whose operand or result is a signaling NaN, and no other.
const EXPECTED_FAILURES: &[(&str, u32, &str)] = &[
    ("conversions", 8, "signaling-nan"),
    ("float_exprs", 20, "signaling-nan"),
    ("float_literals", 8, "signaling-nan"),
    ("float_memory", 16, "signaling-nan"),
    ("float_misc", 16, "signaling-nan"),
    ("imports", 28, "import-limits"),
    ("imports2", 2, "import-limits"),
    ("linking", 4, "import-limits"),
    ("linking0", 1, "multi-memory"),
    ("load1", 5, "multi-memory"),
    ("local_tee", 1, "signaling-nan"),
];

pub struct ElispSpec;

impl BackendUnderTest for ElispSpec {
    fn name(&self) -> &'static str {
        "elisp"
    }

    fn backend(&self) -> &'static (dyn Backend + Sync) {
        &ElispBackend
    }

    fn interpreter(&self) -> PathBuf {
        dewasm_backend_elisp::find_emacs()
            .expect("emacs >= 30 not found on PATH: see docs/testing.md")
    }

    fn run_bytes(&self, source: &str, args: &[&str], stdin: &[u8]) -> Output {
        let path = dewasm_test_helper::write_temp_script(source, "el");
        dewasm_test_helper::run_command_bytes(
            std::process::Command::new(self.interpreter())
                .args(["--batch", "-Q", "-l"])
                .arg(&path)
                .args(args),
            stdin,
        )
    }
}

impl dewasm_test_helper::SpecBackend for ElispSpec {
    fn expected_failures(&self) -> &'static [(&'static str, u32, &'static str)] {
        EXPECTED_FAILURES
    }

    /// The whole testsuite runs in a few seconds, so nothing is left out by default.
    fn curated_files(&self) -> Option<&'static [&'static str]> {
        None
    }

    fn seed_units(&self) -> &'static [&'static str] {
        &[
            "rt/f32-bits",
            "rt/f64-bits",
            "rt/f32-from-bits",
            "rt/f64-from-bits",
            "rt/call",
        ]
    }

    fn generate(
        &self,
        module: &ir::Module,
        counter: u32,
    ) -> anyhow::Result<dewasm_test_helper::Converted> {
        let name = format!("m{counter}");
        let (source, units) = dewasm_backend_elisp::generate_with_units(
            module,
            &name,
            &RuntimeLinkage::Alias(RT.to_string()),
            false,
        )?;
        Ok(dewasm_test_helper::Converted {
            source,
            handle: name,
            units,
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
            "(condition-case err ({}-instantiate {}) \
             (error (princ (format \"toplevel instantiate failed: %S\\n\" err)) (kill-emacs 1)))",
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
        format!("({}-instantiate {})", conv.handle, imports(registered))
    }

    fn invoke(&self, var: &str, name: &str, args: &[WastArg<'_>]) -> Result<String, String> {
        let mut parts = vec![format!("{var}-invoke"), elisp_string(name)];
        for arg in args {
            parts.push(arg_elisp(arg)?);
        }
        Ok(format!("({})", parts.join(" ")))
    }

    fn global_get(&self, var: &str, global: &str) -> String {
        format!("({var}-global-get {})", elisp_string(global))
    }

    fn emit_check(
        &self,
        script: &mut String,
        desc: &str,
        call: &str,
        results: &[WastRet<'_>],
    ) -> Result<(), String> {
        let checks = match results {
            [] => "t".to_string(),
            [r] => ret_check("r", r)?,
            rs => {
                let mut parts = vec![format!("(= (length r) {})", rs.len())];
                for (i, r) in rs.iter().enumerate() {
                    parts.push(ret_check(&format!("(nth {i} r)"), r)?);
                }
                format!("(and {})", parts.join(" "))
            }
        };
        let _ = writeln!(
            script,
            "(ck {} (lambda () {call}) (lambda (r) {checks}))",
            elisp_string(desc)
        );
        Ok(())
    }

    fn emit_check_trap(&self, script: &mut String, desc: &str, call: &str, message: &str) {
        let _ = writeln!(
            script,
            "(ckt {} (lambda () {call}) {})",
            elisp_string(desc),
            elisp_string(message)
        );
    }

    fn emit_check_exhaust(&self, script: &mut String, desc: &str, call: &str) {
        let _ = writeln!(
            script,
            "(ckt {} (lambda () {call}) \"call stack exhausted\")",
            elisp_string(desc)
        );
    }

    fn emit_bare_invoke(&self, script: &mut String, desc: &str, call: &str) {
        let _ = writeln!(
            script,
            "(ck {} (lambda () {call}) (lambda (_) t))",
            elisp_string(desc)
        );
    }

    fn emit_check_unlinkable(&self, script: &mut String, desc: &str, call: &str) {
        let _ = writeln!(script, "(ckl {} (lambda () {call}))", elisp_string(desc));
    }

    fn assemble(
        &self,
        units: &BTreeSet<String>,
        _decls: &str,
        body: &str,
    ) -> anyhow::Result<String> {
        let mut script = String::from(";;; spec.el  -*- lexical-binding: t; coding: utf-8 -*-\n\n");
        script.push_str(&dewasm_backend_elisp::shared_runtime(
            units,
            &format!("{RT}-"),
        )?);
        script.push_str(PREAMBLE);
        script.push_str(body);
        script.push_str(POSTAMBLE);
        Ok(script)
    }
}

/// The imports alist of an instantiation.
/// It always holds the `spectest` host module, and each `register`ed module by its export function.
fn imports(registered: &[(String, String)]) -> String {
    let mut entries = vec!["(cons \"spectest\" #'spectest-export)".to_string()];
    for (name, handle) in registered {
        entries.push(format!("(cons {} #'{handle}-export)", elisp_string(name)));
    }
    format!("(list {})", entries.join(" "))
}

fn arg_elisp(arg: &WastArg<'_>) -> Result<String, String> {
    match arg {
        WastArg::Core(WastArgCore::I32(v)) => Ok((*v as u32).to_string()),
        WastArg::Core(WastArgCore::I64(v)) => Ok((*v as u64).to_string()),
        WastArg::Core(WastArgCore::F32(f)) => Ok(format!("({RT}-f32-from-bits {})", f.bits)),
        WastArg::Core(WastArgCore::F64(f)) => Ok(format!("({RT}-f64-from-bits {})", f.bits)),
        WastArg::Core(WastArgCore::V128(_)) => Err("simd".to_string()),
        WastArg::Core(_) => Err("reference-types".to_string()),
        _ => Err("component-model".to_string()),
    }
}

/// A check of the result `r` against an expected value, by bit pattern for floats.
fn ret_check(r: &str, ret: &WastRet<'_>) -> Result<String, String> {
    match ret {
        WastRet::Core(WastRetCore::I32(v)) => Ok(format!("(eql {r} {})", *v as u32)),
        WastRet::Core(WastRetCore::I64(v)) => Ok(format!("(eql {r} {})", *v as u64)),
        WastRet::Core(WastRetCore::F32(pattern)) => Ok(match pattern {
            NanPattern::CanonicalNan => {
                format!("(= (logand ({RT}-f32-bits {r}) #x7fffffff) #x7fc00000)")
            }
            NanPattern::ArithmeticNan => {
                format!("(= (logand ({RT}-f32-bits {r}) #x7fc00000) #x7fc00000)")
            }
            NanPattern::Value(f) => format!("(eql ({RT}-f32-bits {r}) {})", f.bits),
        }),
        WastRet::Core(WastRetCore::F64(pattern)) => Ok(match pattern {
            NanPattern::CanonicalNan => {
                format!("(= (logand ({RT}-f64-bits {r}) #x7fffffffffffffff) #x7ff8000000000000)")
            }
            NanPattern::ArithmeticNan => {
                format!("(= (logand ({RT}-f64-bits {r}) #x7ff8000000000000) #x7ff8000000000000)")
            }
            NanPattern::Value(f) => format!("(eql ({RT}-f64-bits {r}) {})", f.bits),
        }),
        WastRet::Core(WastRetCore::V128(_)) => Err("simd".to_string()),
        WastRet::Core(WastRetCore::Either(_)) => Err("either-results".to_string()),
        WastRet::Core(_) => Err("reference-types".to_string()),
        _ => Err("component-model".to_string()),
    }
}

const PREAMBLE: &str = r#"
(defvar pass 0)
(defvar fail 0)

(defun ck (desc thunk pred)
  (condition-case err
      (let ((r (funcall thunk)))
        (if (funcall pred r)
            (setq pass (1+ pass))
          (setq fail (1+ fail))
          (princ (format "FAIL: %s (got %S)\n" desc r))))
    (error
     (setq fail (1+ fail))
     (princ (format "FAIL(error %S): %s\n" err desc)))))

;; A trap message matches when either message contains the other.
(defun ckt (desc thunk want)
  (condition-case err
      (progn
        (funcall thunk)
        (setq fail (1+ fail))
        (princ (format "FAIL(no trap, want %s): %s\n" want desc)))
    (dewasm-rt-trap
     (let ((got (cadr err)))
       (if (or (string-search want got) (string-search got want))
           (setq pass (1+ pass))
         (setq fail (1+ fail))
         (princ (format "FAIL(trap %s, want %s): %s\n" got want desc)))))
    (error
     (setq fail (1+ fail))
     (princ (format "FAIL(error %S, want trap %s): %s\n" err want desc)))))

;; Upstream's wording of a link error never matches ours, so only the error symbol counts.
(defun ckl (desc thunk)
  (condition-case err
      (progn
        (funcall thunk)
        (setq fail (1+ fail))
        (princ (format "FAIL(linked, want unlinkable): %s\n" desc)))
    (dewasm-rt-link-error (setq pass (1+ pass)))
    (error
     (setq fail (1+ fail))
     (princ (format "FAIL(error %S, want unlinkable): %s\n" err desc)))))

;; The `spectest' host module: f32 666.6 is the double 666.5999755859375.
(defvar spectest-g-i32 666)
(defvar spectest-g-i64 666)
(defvar spectest-g-f32 666.5999755859375)
(defvar spectest-g-f64 666.6)
(defvar spectest-mem (make-string 65536 0))
(put 'spectest-mem 'wasm-max 2)
(defvar spectest-table (make-vector 10 nil))
(defun spectest-print (&rest _) nil)
(defun spectest-export (name)
  (pcase name
    ((or "print" "print_i32" "print_i64" "print_f32" "print_f64" "print_i32_f32" "print_f64_f64")
     #'spectest-print)
    ("global_i32" 'spectest-g-i32)
    ("global_i64" 'spectest-g-i64)
    ("global_f32" 'spectest-g-f32)
    ("global_f64" 'spectest-g-f64)
    ("memory" 'spectest-mem)
    ("table" 'spectest-table)))

"#;

const POSTAMBLE: &str = r#"
(princ (format "RESULT pass=%d fail=%d\n" pass fail))
(kill-emacs 0)
"#;

dewasm_test_helper::spec_suite!(ElispSpec);
