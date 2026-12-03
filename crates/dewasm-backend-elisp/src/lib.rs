//! Emacs Lisp backend: translates dewasm IR into an Emacs Lisp file plus a bundled runtime.
//!
//! Lowering conventions:
//! - i32/i64 are masked-unsigned integers (decision 2), fixnums or bignums as Emacs chooses.
//!   The signed view comes from `Rt-s32`/`Rt-s64`.
//!   A comparison XORs both sides with the sign bit instead.
//! - f32/f64 are Emacs floats; an f32 result is re-rounded by `Rt-f32`.
//!   Emacs reads and prints a NaN payload (`5.0e+NaN`), so `Rt-f64-bits` recovers it.
//!   Every Emacs NaN is quiet: a signaling NaN cannot be held, and becomes the quiet one.
//! - One instance per generated prefix, as in the Bash backend.
//!   The state of module `foo` is in special variables: `foo--mem`, `foo--g<i>`, `foo--t<i>`.
//!   An imported memory, global, or table is a `defvaralias` of the exporter's variable.
//!   The memory is a unibyte string; `aref` past its end is the bounds check.
//!   `Rt-call` turns the resulting `args-out-of-range` into the out-of-bounds trap.
//! - Control flow has no labels in Emacs Lisp.
//!   A branch sets the per-function register `br` to its label, as in Python (decision 28).
//!   Statements after a possible branch run under `(when (eq br 0) ...)`.
//!   A referenced loop is `(while (progn BODY (when (eq br ID) (setq br 0) t)))`.
//!   A `return` stores its values in `ret` and sets `br` to -1, which no label clears.
//! - Functions are `defun`s; the instance compiles them to byte code before first use.
//!   Byte code calls byte code without recursing on the C stack.
//!   So the call depth is bounded by `max-lisp-eval-depth`, which `Rt-call` raises.
//!
//! The runtime is composed from per-function units under `units/`.
//! A unit names the runtime with the prefix `Rt-`, rewritten at bundle time.
//! It becomes `<prefix>--rt-` under `Embedded` linkage and the alias prefix under `Alias`.

use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::sync::OnceLock;

use anyhow::Result;
use dewasm_backend::masking::{
    bin_operand_context, elides_mask, eq_const_rewrite, fold_and_chain, shift_count_mode,
    shift_width, un_operand_context, MaskContext, ShiftCountMode,
};
use dewasm_backend::{
    check_module_support, comparison, is_boolean, is_wasi_module, module_name_error, type_key,
    wasi_bundled, Backend, CompareOperands, GenOptions, Mode, OutputFile, RuntimeBundler,
    RuntimeLinkage, RuntimeScope, SupportStatus,
};
use dewasm_core::feature::Feature;
use dewasm_core::ir::{
    BinOp, BrTarget, ElemItem, ElemKind, ExportKind, Expr, Func, LoadOp, Module, Stmt, StoreOp,
    Temp, UnOp, ValType,
};

include!(concat!(env!("OUT_DIR"), "/units.rs"));

/// The prefix runtime units spell; [`runtime_prefix`] replaces it in a bundle.
const UNIT_PREFIX: &str = "Rt-";

/// The runtime unit bundler for Emacs Lisp (see `crates/dewasm-backend-elisp/units/`).
pub fn bundler() -> &'static RuntimeBundler {
    static BUNDLER: OnceLock<RuntimeBundler> = OnceLock::new();
    BUNDLER.get_or_init(|| {
        RuntimeBundler::new(
            ";;",
            "  ",
            2,
            vec![
                RuntimeScope {
                    prefix: "rt",
                    open: "",
                    close: "",
                    prelude: Some("rt/_prelude"),
                },
                RuntimeScope {
                    prefix: "wasi",
                    open: "",
                    close: "",
                    prelude: Some("wasi/_prelude"),
                },
            ],
            UNIT_SOURCES,
        )
        .expect("runtime units are well-formed")
    })
}

/// The prefix of every runtime name in an artifact of `name` under `linkage`.
/// `Embedded` keeps the runtime private to the artifact, so two artifacts coexist (decision 62).
pub fn runtime_prefix(name: &str, linkage: &RuntimeLinkage) -> String {
    match linkage {
        RuntimeLinkage::Embedded => format!("{name}--rt-"),
        RuntimeLinkage::Alias(prefix) => format!("{prefix}-"),
    }
}

/// The runtime for the closure of `seeds`, with every name under `prefix`.
/// Generated modules then use `RuntimeLinkage::Alias` with the same prefix, minus its last `-`.
pub fn shared_runtime(seeds: &BTreeSet<String>, prefix: &str) -> Result<String> {
    Ok(bundler().bundle(seeds, 0)?.replace(UNIT_PREFIX, prefix))
}

/// Locate an `emacs` (>= 30) able to run generated files.
/// Honors `$DEWASM_EMACS`, then `emacs`.
/// A missing interpreter is a loud failure at the call site, not here.
pub fn find_emacs() -> Option<std::path::PathBuf> {
    static EMACS: OnceLock<Option<std::path::PathBuf>> = OnceLock::new();
    EMACS.get_or_init(find_emacs_uncached).clone()
}

fn find_emacs_uncached() -> Option<std::path::PathBuf> {
    use std::path::PathBuf;
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(env) = std::env::var("DEWASM_EMACS") {
        candidates.push(PathBuf::from(env));
    }
    candidates.push(PathBuf::from("emacs"));
    // The result is the executable Emacs reports as its own.
    // A launcher script, such as the one `mise` puts around the `conda` package, edits `PATH`.
    // The guest of a standalone program would then see that edit.
    for candidate in candidates {
        let Ok(out) = std::process::Command::new(&candidate)
            .args([
                "--batch",
                "-Q",
                "--eval",
                "(when (>= emacs-major-version 30) \
                 (princ (expand-file-name invocation-name invocation-directory)))",
            ])
            .output()
        else {
            continue;
        };
        let path = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if out.status.success() && !path.is_empty() {
            return Some(PathBuf::from(path));
        }
    }
    None
}

/// The prefix a `--mode standalone` program uses.
/// It is fixed, since nothing outside a self-contained program observes it.
pub const STANDALONE_PREFIX: &str = "program";

pub struct ElispBackend;

impl Backend for ElispBackend {
    fn name(&self) -> &str {
        "elisp"
    }

    fn file_extension(&self) -> &str {
        "el"
    }

    fn has_wasi_p1(&self, name: &str) -> bool {
        bundler().has_unit(&format!("wasi/{name}"))
    }

    fn feature_status(&self, feature: Feature) -> SupportStatus {
        match feature {
            // Emacs floats are IEEE doubles; f32 re-rounds through `Rt-f32`.
            Feature::Floats => SupportStatus::Supported,
            // An imported memory, global, or table is a `defvaralias` of the exporter's variable.
            Feature::ImportedGlobals
            | Feature::ImportedMemories
            | Feature::ImportedTables
            | Feature::MultipleTables
            | Feature::TableBulkOps => SupportStatus::Supported,
            _ => SupportStatus::Unsupported,
        }
    }

    fn generate(&self, module: &Module, opts: &GenOptions) -> Result<Vec<OutputFile>> {
        let name = if opts.mode == Mode::Standalone {
            STANDALONE_PREFIX.to_string()
        } else {
            check_module_name(&opts.module_name)?;
            opts.module_name.clone()
        };
        let mut extra_seeds = BTreeSet::new();
        if opts.mode == Mode::Standalone {
            extra_seeds.insert("rt/trap".to_string());
        }
        let wasi = wasi_bundled(module, opts.default_wasi, bundler());
        let (source, _) = generate_inner(
            module,
            &name,
            &opts.runtime,
            opts.default_wasi,
            &extra_seeds,
            opts.function_names,
        )?;
        let mut out = String::new();
        out.push_str(&format!(
            ";;; {}.el --- Generated by dewasm  -*- lexical-binding: t; coding: utf-8 -*-\n\n",
            opts.module_name
        ));
        out.push_str(";; Generated by dewasm. Do not edit.\n\n;;; Code:\n\n");
        out.push_str(&source);
        if opts.mode == Mode::Standalone {
            out.push('\n');
            out.push_str(&standalone_main(&name, &opts.runtime, wasi));
        } else {
            out.push_str(&format!("\n(provide '{name})\n"));
        }
        out.push_str(&format!("\n;;; {}.el ends here\n", opts.module_name));
        Ok(vec![OutputFile {
            name: format!("{}.el", opts.module_name),
            contents: out.into_bytes(),
        }])
    }
}

/// The program around a standalone module, run as `emacs --batch -Q -l FILE -- ARGS...`.
/// The `--` keeps Emacs from reading `ARGS` as its own options; one leading `--` is dropped.
/// A leading run of `--dir` and `--env` flags sets up WASI; the rest is the guest's `argv[1..]`.
/// No directory can be preopened, so `--dir` flags are read and dropped.
/// An `--env` name given twice keeps its first position and its last value, as Wasmtime does.
/// It exits with the guest's `proc_exit` code, 134 on a trap, and 0 otherwise.
fn standalone_main(name: &str, linkage: &RuntimeLinkage, wasi: bool) -> String {
    let rt = runtime_prefix(name, linkage);
    let set_wasi = if wasi {
        format!(
            "\n    (setq {rt}wasi-args (cons (file-name-nondirectory load-file-name) args)\n          \
             {rt}wasi-env (mapcar #'cdr (nreverse env)))"
        )
    } else {
        String::new()
    };
    format!(
        r#"(defun {name}--usage (flag)
  (mapc #'external-debugging-output (format "%s requires a %s argument\n" flag
                                            (if (equal flag "--env") "NAME[=VAL]" "HOST::GUEST")))
  (kill-emacs 1))

(defun {name}--main ()
  (let ((args command-line-args-left)
        (env nil)
        (done nil))
    (setq command-line-args-left nil)
    (when (equal (car args) "--")
      (setq args (cdr args)))
    (while (and args (not done))
      (let* ((arg (car args))
             (flag (cond ((member arg '("--dir" "--env")) arg)
                         ((string-prefix-p "--dir=" arg) "--dir")
                         ((string-prefix-p "--env=" arg) "--env")))
             (spec (cond ((null flag) nil)
                         ((member arg '("--dir" "--env"))
                          (unless (cdr args) ({name}--usage flag))
                          (setq args (cdr args))
                          (car args))
                         (t (substring arg 6)))))
        (cond ((equal arg "--") (setq args (cdr args) done t))
              ((null flag) (setq done t))
              (t
               (setq args (cdr args))
               (when (equal flag "--env")
                 (let* ((key (car (split-string spec "=")))
                        (entry (cond ((string-search "=" spec) spec)
                                     ((getenv key) (concat key "=" (getenv key)))))
                        (cell (assoc key env)))
                   (cond ((null entry))
                         (cell (setcdr cell entry))
                         (t (push (cons key entry) env)))))))))
{set_wasi}
    (kill-emacs
     (condition-case err
         (progn ({name}-instantiate nil) ({name}-invoke "_start") 0)
       ({rt}exit (cadr err))
       ({rt}trap
        (mapc #'external-debugging-output (format "trap: %s\n" (cadr err)))
        134)))))

({name}--main)
"#
    )
}

/// The library-mode module name is the prefix of every generated name, used unchanged.
/// It is `-`-separated segments of `[A-Za-z0-9]`, starting with a letter.
/// It is also the feature `provide` names, so a file `foo.el` loads with `(require 'foo)`.
fn check_module_name(name: &str) -> Result<()> {
    let ok = name.starts_with(|c: char| c.is_ascii_alphabetic())
        && name
            .split('-')
            .all(|seg| !seg.is_empty() && seg.chars().all(|c| c.is_ascii_alphanumeric()));
    if ok {
        Ok(())
    } else {
        Err(module_name_error(
            "elisp",
            name,
            "a symbol prefix: `-`-separated segments of [A-Za-z0-9], starting with a letter \
             (e.g. add, sqlite3-shell)",
        ))
    }
}

/// An Emacs Lisp string literal.
/// A control character is a three-digit octal escape, so no line ending is ever converted.
/// Every other character stands for itself in the UTF-8 source.
pub fn elisp_string(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if (c as u32) < 0x20 || c == '\u{7f}' => out.push_str(&format!("\\{:03o}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Returns the module source and the runtime units it needs.
/// For `Embedded`, those units are already bundled inside.
pub fn generate_with_units(
    module: &Module,
    name: &str,
    linkage: &RuntimeLinkage,
    default_wasi: bool,
) -> Result<(String, BTreeSet<String>)> {
    generate_inner(module, name, linkage, default_wasi, &BTreeSet::new(), false)
}

fn generate_inner(
    module: &Module,
    name: &str,
    linkage: &RuntimeLinkage,
    default_wasi: bool,
    extra_seeds: &BTreeSet<String>,
    function_names: bool,
) -> Result<(String, BTreeSet<String>)> {
    check_module_support(&ElispBackend, module)?;
    let rt = runtime_prefix(name, linkage);
    let gen = Gen {
        module,
        name: name.to_string(),
        rt: rt.clone(),
        default_wasi,
        function_names,
        uses: RefCell::new(extra_seeds.clone()),
        ret_var: Cell::new(false),
        mv_var: Cell::new(false),
        br_var: Cell::new(false),
    };
    let body = gen.module_body();
    let uses = gen.uses.into_inner();
    let mut out = String::new();
    if matches!(linkage, RuntimeLinkage::Embedded) && !uses.is_empty() {
        out.push_str(&shared_runtime(&uses, &rt)?);
        out.push('\n');
    }
    out.push_str(&body);
    Ok((out, uses))
}

/// A writer of Lisp text.
/// `open` starts a form whose closing parenthesis `close` later appends to the last line.
struct LispWriter {
    buf: String,
    indent: usize,
    last_is_comment: bool,
}

impl LispWriter {
    fn new() -> Self {
        LispWriter {
            buf: String::new(),
            indent: 0,
            last_is_comment: false,
        }
    }

    fn line(&mut self, s: impl AsRef<str>) {
        let s = s.as_ref();
        if !s.is_empty() {
            for _ in 0..self.indent {
                self.buf.push_str("  ");
            }
            self.buf.push_str(s);
        }
        self.buf.push('\n');
        self.last_is_comment = s.trim_start().starts_with(';');
    }

    fn open(&mut self, s: impl AsRef<str>) {
        self.line(s);
        self.indent += 1;
    }

    fn dedent(&mut self) {
        self.indent -= 1;
    }

    /// Close the innermost form.
    /// A comment would hide the parenthesis, so after one it goes on its own line.
    fn close(&mut self) {
        self.indent -= 1;
        if self.last_is_comment || !self.buf.ends_with('\n') {
            self.line(")");
            return;
        }
        self.buf.pop();
        self.buf.push_str(")\n");
    }

    fn raw(&mut self, s: &str) {
        self.buf.push_str(s);
        self.last_is_comment = s
            .trim_end()
            .lines()
            .last()
            .is_some_and(|l| l.trim_start().starts_with(';'));
    }

    fn finish(self) -> String {
        self.buf
    }
}

/// The label a `return` sets `br` to; no label clears it, so it reaches the end of the function.
const RETURN_LABEL: u32 = u32::MAX;

const M32: &str = "4294967295";
const M64: &str = "18446744073709551615";

/// Fixnums cover the signed 62-bit range.
/// An exposed intermediate under this bound stays a fixnum.
const ELISION_LIMIT: i128 = 1 << 61;

fn elide(ctx: MaskContext, e: &Expr) -> bool {
    elides_mask(e, ctx, ELISION_LIMIT)
}

fn temp(t: Temp) -> String {
    format!("s{}", t.depth)
}

fn default_value(ty: ValType) -> &'static str {
    dewasm_backend::default_value(ty, "nil")
}

/// A structural type key (see [`type_key`]) as an interned symbol name.
/// A symbol cannot hold the `,` of the shared spelling, so it becomes `.`.
fn type_symbol_name(ty: &dewasm_core::ir::FuncType) -> String {
    format!(
        "wasm:{}",
        type_key(ty, dewasm_backend::val_name).replace(',', ".")
    )
}

/// An Emacs float literal for a double, NaN payloads and infinities included.
/// The reader takes `P.0e+NaN` as the quiet NaN of payload `P`.
fn f64_literal(bits: u64) -> String {
    let v = f64::from_bits(bits);
    let sign = if bits >> 63 == 1 { "-" } else { "" };
    if v.is_nan() {
        format!("{sign}{}.0e+NaN", bits & ((1 << 51) - 1))
    } else if v.is_infinite() {
        format!("{sign}1.0e+INF")
    } else {
        format!("{v:?}")
    }
}

fn f32_literal(bits: u32) -> String {
    let v = f32::from_bits(bits);
    if v.is_nan() {
        let double = (u64::from(bits >> 31) << 63)
            | 0x7ff0_0000_0000_0000
            | (u64::from(bits & 0x7f_ffff) << 29);
        f64_literal(double)
    } else {
        f64_literal((v as f64).to_bits())
    }
}

fn mask32_unless(elide: bool, e: String) -> String {
    if elide {
        e
    } else {
        format!("(logand {e} {M32})")
    }
}

fn mask64_unless(elide: bool, e: String) -> String {
    if elide {
        e
    } else {
        format!("(logand {e} {M64})")
    }
}

/// The shift `op` of the rendered operand `a` by a count that reduces to 0.
fn unshifted(op: BinOp, a: String, elide_mask: bool) -> String {
    match op {
        BinOp::I32Shl if !elide_mask => format!("(logand {a} {M32})"),
        BinOp::I64Shl if !elide_mask => format!("(logand {a} {M64})"),
        _ => a,
    }
}

struct Gen<'a> {
    module: &'a Module,
    /// The prefix of every module name: `name--mem`, `name--f3`, `name-instantiate`.
    name: String,
    /// The prefix of every runtime name, from [`runtime_prefix`].
    rt: String,
    default_wasi: bool,
    function_names: bool,
    uses: RefCell<BTreeSet<String>>,
    /// Whether the function being rendered needs the `ret` variable.
    ret_var: Cell<bool>,
    /// Whether the function being rendered took several results from a call.
    mv_var: Cell<bool>,
    /// Whether the function being rendered reads or writes the branch register `br`.
    br_var: Cell<bool>,
}

impl<'a> Gen<'a> {
    fn use_unit(&self, id: &str) {
        self.uses.borrow_mut().insert(id.to_string());
    }

    /// Reference the runtime function of unit `rt/<name>`.
    fn rt(&self, name: &str) -> String {
        self.use_unit(&format!("rt/{name}"));
        format!("{}{name}", self.rt)
    }

    fn mem(&self) -> String {
        format!("{}--mem", self.name)
    }

    fn func_name(&self, func_idx: u32) -> String {
        let suffix =
            dewasm_backend::function_name_suffix(self.module, func_idx, self.function_names);
        format!("{}--f{func_idx}{suffix}", self.name)
    }

    fn func_value(&self, func_idx: u32) -> String {
        if (func_idx as usize) < self.module.imported_funcs.len() {
            format!("{}--if{func_idx}", self.name)
        } else {
            format!("#'{}", self.func_name(func_idx))
        }
    }

    fn type_symbol(&self, type_idx: u32) -> String {
        format!(
            "'{}",
            type_symbol_name(&self.module.types[type_idx as usize])
        )
    }

    fn call_string(&self, func_idx: u32, args: &[String]) -> String {
        let mut parts = if (func_idx as usize) < self.module.imported_funcs.len() {
            vec![
                "funcall".to_string(),
                format!("{}--if{func_idx}", self.name),
            ]
        } else {
            vec![self.func_name(func_idx)]
        };
        parts.extend(args.iter().cloned());
        format!("({})", parts.join(" "))
    }

    fn module_body(&self) -> String {
        let m = self.module;
        let n = &self.name;
        let mut w = LispWriter::new();
        if m.imported_memory.is_some() {
            w.line(format!("(defvar {n}--mem)"));
        } else {
            w.line(format!("(defvar {n}--mem nil)"));
        }
        for i in 0..m.imported_globals.len() {
            w.line(format!("(defvar {n}--g{i})"));
        }
        for (i, g) in m.globals.iter().enumerate() {
            let idx = m.imported_globals.len() + i;
            w.line(format!("(defvar {n}--g{idx} {})", default_value(g.ty)));
        }
        for i in 0..m.imported_tables.len() {
            w.line(format!("(defvar {n}--t{i})"));
        }
        for i in 0..m.tables.len() {
            w.line(format!(
                "(defvar {n}--t{} nil)",
                m.imported_tables.len() + i
            ));
        }
        for i in 0..m.imported_funcs.len() {
            w.line(format!("(defvar {n}--if{i} nil)"));
        }
        for i in 0..m.datas.len() {
            w.line(format!("(defvar {n}--data{i} \"\")"));
        }
        for i in 0..m.elems.len() {
            w.line(format!("(defvar {n}--elem{i} [])"));
        }
        let mut out = w.finish();
        for (i, func) in m.funcs.iter().enumerate() {
            let idx = m.num_imported_funcs() + i as u32;
            out.push('\n');
            out.push_str(&self.function(idx, func));
        }
        out.push('\n');
        out.push_str(&self.instance());
        out
    }

    fn instance(&self) -> String {
        let m = self.module;
        let n = &self.name;
        let mut w = LispWriter::new();
        // The defined functions, compiled before first use.
        // Interpreted code recurses on the C stack, which a deep guest recursion overflows.
        let funcs: Vec<String> = (0..m.funcs.len())
            .map(|i| self.func_name(m.num_imported_funcs() + i as u32))
            .collect();
        w.open(format!("(defun {n}--compile ()"));
        w.open(format!(
            "(unless (or (null '({})) (compiled-function-p (symbol-function '{})))",
            funcs.join(" "),
            funcs.first().map(String::as_str).unwrap_or("ignore")
        ));
        w.line("(require 'bytecomp)");
        w.open("(let ((byte-compile-warnings nil))");
        w.open(format!("(dolist (f '({}))", funcs.join(" ")));
        w.line("(byte-compile f)");
        w.close();
        w.close();
        w.close();
        w.close();
        w.line("");

        w.open(format!("(defun {n}-instantiate (&optional imports)"));
        w.line(format!(
            "\"Instantiate the module `{n}'.\nIMPORTS is an alist from module names to providers.\""
        ));
        w.line(format!("({n}--compile)"));
        let import = |kind: &str, module: &str, name: &str| {
            format!(
                "({} imports {} {} '{kind})",
                self.rt("import"),
                elisp_string(module),
                elisp_string(name)
            )
        };
        let missing = |module: &str, name: &str| {
            format!(
                "({} {})",
                self.rt("link-error"),
                elisp_string(&format!("missing import {module}.{name}"))
            )
        };
        for (i, import_def) in m.imported_funcs.iter().enumerate() {
            let fallback = if is_wasi_module(&import_def.module) && self.default_wasi {
                let unit = format!("wasi/{}", import_def.name);
                if bundler().has_unit(&unit) {
                    self.use_unit(&unit);
                    // The bundled WASI reads this instance's memory only once an import falls back.
                    format!(
                        "(progn (setq {}wasi-memory '{n}--mem) #'{}wasi-{})",
                        self.rt, self.rt, import_def.name
                    )
                } else {
                    // ENOSYS: the built-in WASI does not implement this function.
                    "(lambda (&rest _) 52)".to_string()
                }
            } else {
                missing(&import_def.module, &import_def.name)
            };
            w.line(format!(
                "(setq {n}--if{i} (or {} {fallback}))",
                import("func", &import_def.module, &import_def.name)
            ));
        }
        if let Some(mem) = &m.imported_memory {
            w.line(format!(
                "(defvaralias '{n}--mem (or {} {}))",
                import("memory", &mem.module, &mem.name),
                missing(&mem.module, &mem.name)
            ));
        } else if let Some(mem) = &m.memory {
            w.line(format!(
                "(setq {n}--mem (make-string {} 0))",
                mem.min_pages * 65536
            ));
            w.line(format!(
                "(put '{n}--mem 'wasm-max {})",
                mem.max_pages
                    .map(|p| p.to_string())
                    .unwrap_or_else(|| "nil".to_string())
            ));
        }
        for (i, g) in m.imported_globals.iter().enumerate() {
            w.line(format!(
                "(defvaralias '{n}--g{i} (or {} {}))",
                import("global", &g.module, &g.name),
                missing(&g.module, &g.name)
            ));
        }
        for (i, t) in m.imported_tables.iter().enumerate() {
            w.line(format!(
                "(defvaralias '{n}--t{i} (or {} {}))",
                import("table", &t.module, &t.name),
                missing(&t.module, &t.name)
            ));
        }
        for (i, g) in m.globals.iter().enumerate() {
            let idx = m.imported_globals.len() + i;
            w.line(format!("(setq {n}--g{idx} {})", self.masked(&g.init)));
        }
        for (i, t) in m.tables.iter().enumerate() {
            let idx = m.imported_tables.len() + i;
            w.line(format!("(setq {n}--t{idx} (make-vector {} nil))", t.min));
        }
        for (i, elem) in m.elems.iter().enumerate() {
            let items: Vec<String> = elem
                .items
                .iter()
                .map(|item| match item {
                    ElemItem::Func(f) => format!(
                        "(cons '{} {})",
                        type_symbol_name(m.func_type(*f)),
                        self.func_value(*f)
                    ),
                    ElemItem::Null => "nil".to_string(),
                    ElemItem::Global(g) => format!("{n}--g{g}"),
                })
                .collect();
            match &elem.kind {
                ElemKind::Declared => w.line(format!("(setq {n}--elem{i} [])")),
                ElemKind::Passive => {
                    w.line(format!("(setq {n}--elem{i} (vector {}))", items.join(" ")))
                }
                ElemKind::Active {
                    table_index,
                    offset,
                } => {
                    w.line(format!("(setq {n}--elem{i} (vector {}))", items.join(" ")));
                    w.line(format!(
                        "({} {n}--t{table_index} {} {n}--elem{i} 0 {})",
                        self.rt("table-init"),
                        self.masked(offset),
                        elem.items.len()
                    ));
                    w.line(format!("(setq {n}--elem{i} [])"));
                }
            }
        }
        for (i, data) in m.datas.iter().enumerate() {
            let bytes = if data.data.is_empty() {
                "\"\"".to_string()
            } else {
                format!("(base64-decode-string \"{}\")", base64(&data.data))
            };
            w.line(format!("(setq {n}--data{i} {bytes})"));
            if let Some(offset) = &data.offset {
                w.line(format!(
                    "({} {n}--mem {} {n}--data{i} 0 {})",
                    self.rt("mem-init"),
                    self.masked(offset),
                    data.data.len()
                ));
                w.line(format!("(setq {n}--data{i} \"\")"));
            }
        }
        if let Some(start) = m.start {
            w.line(format!(
                "({} {} nil)",
                self.rt("call"),
                self.func_value(start)
            ));
        }
        w.line("t)");
        w.dedent();
        w.line("");

        // Every export by name: a function, or the symbol of the variable holding the value.
        // A module importing from this one takes these values unchanged.
        w.open(format!("(defun {n}-export (name)"));
        w.line(format!(
            "\"The export NAME of `{n}': a function, or the symbol of a variable.\""
        ));
        w.open("(pcase name");
        for export in &m.exports {
            let value = match export.kind {
                ExportKind::Func(f) => self.func_value(f),
                ExportKind::Global(g) => format!("'{n}--g{g}"),
                ExportKind::Table(t) => format!("'{n}--t{t}"),
                ExportKind::Memory => format!("'{n}--mem"),
                // Exception handling is declared unsupported, so no tag reaches here.
                ExportKind::Tag(_) => "nil".to_string(),
            };
            w.line(format!("({} {value})", elisp_string(&export.name)));
        }
        w.close();
        w.close();
        w.line("");
        w.open(format!("(defun {n}-invoke (name &rest args)"));
        w.line(format!(
            "\"Call the exported function NAME of `{n}' with ARGS.\""
        ));
        w.line(format!("({} ({n}-export name) args))", self.rt("call")));
        w.dedent();
        w.line("");
        w.open(format!("(defun {n}-global-get (name)"));
        w.line(format!(
            "\"The value of the exported global NAME of `{n}'.\""
        ));
        w.line(format!("(symbol-value ({n}-export name)))"));
        w.dedent();
        w.finish()
    }

    fn function(&self, idx: u32, func: &Func) -> String {
        let ty = &self.module.types[func.type_idx as usize];
        let params: Vec<String> = (0..ty.params.len()).map(|i| format!("l{i}")).collect();
        self.ret_var.set(false);
        self.mv_var.set(false);
        self.br_var.set(false);
        let mut bw = LispWriter::new();
        bw.indent = 2;
        let mut guarded = false;
        let tail_value = self.emit_body(&mut bw, &func.body, &mut guarded);
        let body = bw.finish();

        let mut bindings: Vec<String> = Vec::new();
        for (k, ty) in func.locals.iter().enumerate() {
            bindings.push(format!("(l{} {})", params.len() + k, default_value(*ty)));
        }
        let mut depths: Vec<u32> = func.temps.iter().map(|t| t.depth).collect();
        depths.dedup();
        for d in depths {
            bindings.push(format!("(s{d} 0)"));
        }
        if self.br_var.get() {
            bindings.push("(br 0)".to_string());
        }
        if self.ret_var.get() {
            bindings.push("(ret nil)".to_string());
        }
        if self.mv_var.get() {
            bindings.push("(mv nil)".to_string());
        }
        let mut w = LispWriter::new();
        w.open(format!(
            "(defun {} ({})",
            self.func_name(idx),
            params.join(" ")
        ));
        w.open(format!("(let ({})", bindings.join(" ")));
        w.raw(&body);
        match tail_value {
            Some(v) => w.line(v),
            None if self.ret_var.get() => w.line("ret"),
            None => w.line("nil"),
        }
        w.close();
        w.close();
        let text = w.finish();
        if bindings.is_empty() {
            // `(let () BODY)` is BODY: drop the form and one level of its indentation.
            let mut lines = text.lines();
            let head = lines.next().unwrap_or_default();
            let mut out = String::from(head);
            out.push('\n');
            for line in lines.skip(1) {
                out.push_str(line.strip_prefix("  ").unwrap_or(line));
                out.push('\n');
            }
            let trimmed = out.trim_end_matches('\n').trim_end_matches(')').to_string();
            let closes = out.trim_end_matches('\n').len() - trimmed.len();
            return format!("{trimmed}{}\n", ")".repeat(closes - 1));
        }
        text
    }

    /// Emit a function body.
    /// A body whose only `return` is its last statement yields that value directly.
    /// Otherwise every `return` stores into `ret`, and the function ends with it.
    fn emit_body(&self, w: &mut LispWriter, body: &[Stmt], guarded: &mut bool) -> Option<String> {
        let last = body.iter().rposition(|s| !matches!(s, Stmt::SourceLine(_)));
        let other_returns = |stmts: &[Stmt]| {
            Stmt::any(stmts, &mut |s| match s {
                Stmt::Return { .. } => true,
                Stmt::Br(BrTarget::Return { .. })
                | Stmt::BrIf {
                    target: BrTarget::Return { .. },
                    ..
                } => true,
                Stmt::BrTable {
                    targets, default, ..
                } => {
                    matches!(default, BrTarget::Return { .. })
                        || targets.iter().any(|t| matches!(t, BrTarget::Return { .. }))
                }
                _ => false,
            })
        };
        match last.map(|i| (&body[i], i)) {
            Some((Stmt::Return { values }, i)) if !other_returns(&body[..i]) => {
                // Every label of the body is bound inside it, and no other `return` exists.
                // So no branch is pending here, and the value needs no guard.
                self.emit_seq(w, &body[..i], guarded);
                Some(
                    self.return_value(values)
                        .unwrap_or_else(|| "nil".to_string()),
                )
            }
            _ => {
                self.emit_seq(w, body, guarded);
                None
            }
        }
    }

    /// The value a `return` of `values` yields: one value, a list of several, or none.
    fn return_value(&self, values: &[Expr]) -> Option<String> {
        match values {
            [] => None,
            [v] => Some(self.masked(v)),
            vs => Some(format!(
                "(list {})",
                vs.iter()
                    .map(|v| self.masked(v))
                    .collect::<Vec<_>>()
                    .join(" ")
            )),
        }
    }

    /// Emit a statement sequence, threading `guarded`.
    /// `guarded` says whether a preceding statement may have left a branch pending in `br`.
    /// A guarded run of statements sits inside one `(when (eq br 0) ...)`.
    /// A statement that can leave `br` set closes it; the next statement opens a new one.
    /// Returns the labels the sequence branches to without binding them.
    fn emit_seq(&self, w: &mut LispWriter, stmts: &[Stmt], guarded: &mut bool) -> BTreeSet<u32> {
        let mut free = BTreeSet::new();
        let mut open = false;
        for stmt in stmts {
            if let Stmt::SourceLine(pos) = stmt {
                let file = &self.module.debug_files[pos.file as usize];
                w.line(format!(";; {file}:{}", pos.line));
                continue;
            }
            if !stmt_emits(stmt) {
                continue;
            }
            if *guarded && !open {
                self.br_var.set(true);
                w.open("(when (eq br 0)");
                open = true;
            }
            let may_set = match stmt {
                Stmt::Block { label, body } => {
                    let mut inner_guarded = false;
                    let mut inner = self.emit_seq(w, body, &mut inner_guarded);
                    if label.referenced {
                        w.line(format!("(when (eq br {}) (setq br 0))", label.id));
                    }
                    inner.remove(&label.id);
                    let escapes = !inner.is_empty();
                    free.extend(inner);
                    escapes
                }
                Stmt::Loop { label, body } => {
                    let mut inner_guarded = false;
                    if label.referenced {
                        w.open("(while");
                        w.open("(progn");
                        let mut inner = self.emit_seq(w, body, &mut inner_guarded);
                        w.line(format!("(when (eq br {}) (setq br 0) t)", label.id));
                        w.close();
                        w.close();
                        inner.remove(&label.id);
                        let escapes = !inner.is_empty();
                        free.extend(inner);
                        escapes
                    } else {
                        let mut inner = self.emit_seq(w, body, &mut inner_guarded);
                        inner.remove(&label.id);
                        let escapes = !inner.is_empty();
                        free.extend(inner);
                        escapes
                    }
                }
                Stmt::If {
                    label,
                    cond,
                    then,
                    els,
                } => {
                    w.open(format!("(if {}", self.cond(cond)));
                    w.open("(progn");
                    let mut tg = false;
                    let mut inner = self.emit_seq(w, then, &mut tg);
                    w.close();
                    let mut eg = false;
                    inner.extend(self.emit_seq(w, els, &mut eg));
                    w.close();
                    if label.referenced {
                        w.line(format!("(when (eq br {}) (setq br 0))", label.id));
                    }
                    inner.remove(&label.id);
                    let escapes = !inner.is_empty();
                    free.extend(inner);
                    escapes
                }
                _ => {
                    self.simple_stmt(w, stmt);
                    self.collect_leaf_free_targets(stmt, &mut free)
                }
            };
            if may_set {
                *guarded = true;
                if open {
                    w.close();
                    open = false;
                }
            }
        }
        if open {
            w.close();
        }
        free
    }

    fn collect_leaf_free_targets(&self, stmt: &Stmt, free: &mut BTreeSet<u32>) -> bool {
        let mut add = |t: &BrTarget| match t {
            BrTarget::Return { .. } => {
                free.insert(RETURN_LABEL);
            }
            BrTarget::Label { label, .. } => {
                free.insert(*label);
            }
        };
        match stmt {
            Stmt::Br(t) | Stmt::BrIf { target: t, .. } => {
                add(t);
                true
            }
            Stmt::BrTable {
                targets, default, ..
            } => {
                add(default);
                targets.iter().for_each(add);
                true
            }
            Stmt::Return { .. } => {
                free.insert(RETURN_LABEL);
                true
            }
            _ => false,
        }
    }

    /// The forms of a branch: the moves into the target's slots, then the jump.
    fn branch_forms(&self, target: &BrTarget) -> String {
        self.br_var.set(true);
        match target {
            BrTarget::Return { values } => self.return_forms(values),
            BrTarget::Label { label, assigns, .. } => {
                let mut parts: Vec<String> = assigns
                    .iter()
                    .map(|(dst, src)| format!("{} {}", temp(*dst), temp(*src)))
                    .collect();
                parts.push(format!("br {label}"));
                format!("(setq {})", parts.join(" "))
            }
        }
    }

    fn return_forms(&self, values: &[Expr]) -> String {
        self.br_var.set(true);
        self.ret_var.set(true);
        match self.return_value(values) {
            Some(v) => format!("(setq ret {v} br -1)"),
            None => "(setq br -1)".to_string(),
        }
    }

    fn simple_stmt(&self, w: &mut LispWriter, stmt: &Stmt) {
        let n = &self.name;
        match stmt {
            Stmt::Assign { dst, expr } => {
                w.line(format!("(setq {} {})", temp(*dst), self.masked(expr)));
            }
            Stmt::LocalSet { idx, expr } => {
                w.line(format!("(setq l{idx} {})", self.masked(expr)));
            }
            Stmt::GlobalSet { idx, expr } => {
                w.line(format!("(setq {n}--g{idx} {})", self.masked(expr)));
            }
            Stmt::Store {
                op,
                addr,
                value,
                offset,
            } => w.line(self.store(*op, addr, value, *offset)),
            Stmt::Br(target) => w.line(self.branch_forms(target)),
            Stmt::BrIf { cond, target } => {
                w.line(format!(
                    "(when {} {})",
                    self.cond(cond),
                    self.branch_forms(target)
                ));
            }
            Stmt::BrTable {
                index,
                targets,
                default,
            } => {
                if targets.is_empty() {
                    w.line(self.branch_forms(default));
                    return;
                }
                // `cond` over `eq` tests of one variable compiles to a jump table.
                w.open(format!("(let ((bt {}))", self.masked(index)));
                w.open("(cond");
                for (k, target) in targets.iter().enumerate() {
                    w.line(format!("((eq bt {k}) {})", self.branch_forms(target)));
                }
                w.line(format!("(t {})", self.branch_forms(default)));
                w.close();
                w.close();
            }
            Stmt::Return { values } => w.line(self.return_forms(values)),
            Stmt::Call {
                func,
                args,
                results,
            } => {
                let args: Vec<String> = args.iter().map(|a| self.masked(a)).collect();
                let call = self.call_string(*func, &args);
                w.line(self.assign_results(results, call));
            }
            Stmt::CallIndirect {
                type_idx,
                table_index,
                index,
                args,
                results,
            } => {
                let mut parts = vec![
                    "funcall".to_string(),
                    format!(
                        "({} {n}--t{table_index} {} {})",
                        self.rt("table-func"),
                        self.masked(index),
                        self.type_symbol(*type_idx)
                    ),
                ];
                parts.extend(args.iter().map(|a| self.masked(a)));
                let call = format!("({})", parts.join(" "));
                w.line(self.assign_results(results, call));
            }
            Stmt::MemoryGrow { dst, delta } => {
                w.line(format!(
                    "(setq {} ({} '{} {}))",
                    temp(*dst),
                    self.rt("mem-grow"),
                    self.mem(),
                    self.masked(delta)
                ));
            }
            Stmt::MemoryCopy { dst, src, len } => {
                w.line(format!(
                    "({} {} {} {} {})",
                    self.rt("mem-copy"),
                    self.mem(),
                    self.masked(dst),
                    self.masked(src),
                    self.masked(len)
                ));
            }
            Stmt::MemoryFill { dst, val, len } => {
                w.line(format!(
                    "({} {} {} {} {})",
                    self.rt("mem-fill"),
                    self.mem(),
                    self.masked(dst),
                    self.masked(val),
                    self.masked(len)
                ));
            }
            Stmt::MemoryInit { seg, dst, src, len } => {
                w.line(format!(
                    "({} {} {} {n}--data{seg} {} {})",
                    self.rt("mem-init"),
                    self.mem(),
                    self.masked(dst),
                    self.masked(src),
                    self.masked(len)
                ));
            }
            Stmt::DataDrop { seg } => w.line(format!("(setq {n}--data{seg} \"\")")),
            Stmt::TableInit {
                seg,
                table_index,
                dst,
                src,
                len,
            } => {
                w.line(format!(
                    "({} {n}--t{table_index} {} {n}--elem{seg} {} {})",
                    self.rt("table-init"),
                    self.masked(dst),
                    self.masked(src),
                    self.masked(len)
                ));
            }
            Stmt::TableCopy {
                dst_table,
                src_table,
                dst,
                src,
                len,
            } => {
                w.line(format!(
                    "({} {n}--t{dst_table} {n}--t{src_table} {} {} {})",
                    self.rt("table-copy"),
                    self.masked(dst),
                    self.masked(src),
                    self.masked(len)
                ));
            }
            Stmt::ElemDrop { seg } => w.line(format!("(setq {n}--elem{seg} [])")),
            Stmt::Unreachable => {
                w.line(format!("({} \"unreachable\")", self.rt("trap")));
            }
            Stmt::SourceLine(_) => unreachable!("emitted by `emit_seq`"),
            // `check_module_support` refuses exception handling and tail calls.
            Stmt::ReturnCall { .. }
            | Stmt::ReturnCallIndirect { .. }
            | Stmt::TryTable { .. }
            | Stmt::Throw { .. }
            | Stmt::ThrowRef { .. } => unreachable!("rejected by check_module_support"),
            Stmt::Block { .. } | Stmt::Loop { .. } | Stmt::If { .. } => {
                unreachable!("structured statement routed to simple_stmt")
            }
        }
    }

    fn assign_results(&self, results: &[Temp], call: String) -> String {
        match results {
            [] => call,
            [r] => format!("(setq {} {call})", temp(*r)),
            rs => {
                self.mv_var.set(true);
                let mut parts = vec![format!("mv {call}")];
                for (i, r) in rs.iter().enumerate() {
                    parts.push(format!("{} (nth {i} mv)", temp(*r)));
                }
                format!("(setq {})", parts.join(" "))
            }
        }
    }

    /// The effective address of a memory access: the base plus the static offset.
    /// The sum of an i32 and an offset below 2^32 is a fixnum, and `aref` checks it.
    fn address(&self, addr: &Expr, offset: u64) -> String {
        if offset == 0 {
            return self.masked(addr);
        }
        if let Expr::I32Const(base) = addr {
            return (u64::from(*base) + offset).to_string();
        }
        format!("(+ {} {offset})", self.masked(addr))
    }

    fn load(&self, op: LoadOp, addr: &Expr, offset: u64) -> String {
        use LoadOp::*;
        let a = self.address(addr, offset);
        let m = self.mem();
        let unit = match op {
            I32Load8U | I64Load8U => return format!("(aref {m} {a})"),
            I32Load | I64Load32U => "load-i32",
            I64Load => "load-i64",
            F32Load => "load-f32",
            F64Load => "load-f64",
            I32Load8S => "load-i32-8s",
            I32Load16S => "load-i32-16s",
            I32Load16U | I64Load16U => "load-16",
            I64Load8S => "load-i64-8s",
            I64Load16S => "load-i64-16s",
            I64Load32S => "load-i64-32s",
        };
        format!("({} {m} {a})", self.rt(unit))
    }

    fn store(&self, op: StoreOp, addr: &Expr, value: &Expr, offset: u64) -> String {
        use StoreOp::*;
        let a = self.address(addr, offset);
        let m = self.mem();
        let v = self.masked(value);
        match op {
            I32Store8 | I64Store8 => format!("(aset {m} {a} (logand {v} 255))"),
            I32Store => format!("({} {m} {a} {v})", self.rt("store-i32")),
            I64Store32 => format!("({} {m} {a} (logand {v} {M32}))", self.rt("store-i32")),
            I32Store16 | I64Store16 => {
                format!("({} {m} {a} (logand {v} 65535))", self.rt("store-16"))
            }
            I64Store => format!("({} {m} {a} {v})", self.rt("store-i64")),
            F32Store => format!("({} {m} {a} {v})", self.rt("store-f32")),
            F64Store => format!("({} {m} {a} {v})", self.rt("store-f64")),
        }
    }

    fn masked(&self, expr: &Expr) -> String {
        self.expr(expr, MaskContext::Masked)
    }

    fn expr(&self, expr: &Expr, ctx: MaskContext) -> String {
        match expr {
            Expr::I32Const(v) => v.to_string(),
            Expr::I64Const(v) => v.to_string(),
            Expr::F32Const(bits) => f32_literal(*bits),
            Expr::F64Const(bits) => f64_literal(*bits),
            Expr::Temp(t) => temp(*t),
            Expr::LocalGet(idx) => format!("l{idx}"),
            Expr::GlobalGet(idx) => format!("{}--g{idx}", self.name),
            Expr::Un(UnOp::I32Eqz | UnOp::I64Eqz, a) if is_boolean(a) => {
                format!("(if {} 0 1)", self.cond(a))
            }
            Expr::Un(op, a) => {
                let a = self.expr(a, un_operand_context(*op));
                self.un(*op, &a, elide(ctx, expr))
            }
            Expr::Bin(op, a, b) => {
                if matches!(op, BinOp::I32And | BinOp::I64And) {
                    if let Some((e, c)) = fold_and_chain(a, b) {
                        return format!("(logand {} {c})", self.expr(e, MaskContext::Reducing));
                    }
                }
                if let Some((ra, rb)) = self.eq_rewrite_operands(*op, a, b) {
                    return self.bin(*op, &ra, &rb, false);
                }
                let ra = self.expr(a, bin_operand_context(*op, 0, b, ctx));
                let rb = match shift_width(*op) {
                    Some(bits) => match self.shift_count(b, bits) {
                        Some(rb) => rb,
                        None => return unshifted(*op, ra, elide(ctx, expr)),
                    },
                    None => self.expr(b, bin_operand_context(*op, 1, a, ctx)),
                };
                self.bin(*op, &ra, &rb, elide(ctx, expr))
            }
            Expr::Load { op, addr, offset } => self.load(*op, addr, *offset),
            Expr::Select { cond, then, els } => format!(
                "(if {} {} {})",
                self.cond(cond),
                self.masked(then),
                self.masked(els)
            ),
            Expr::MemorySize => format!("(/ (length {}) 65536)", self.mem()),
        }
    }

    /// A shift count reduced modulo the width, as the shared analysis allows.
    /// `None` is a constant that reduces to 0.
    fn shift_count(&self, b: &Expr, bits: u32) -> Option<String> {
        Some(match shift_count_mode(b, bits, ELISION_LIMIT) {
            ShiftCountMode::Identity => return None,
            ShiftCountMode::Constant(c) => c.to_string(),
            ShiftCountMode::InRange => self.expr(b, MaskContext::Masked),
            ShiftCountMode::Masked => {
                format!(
                    "(logand {} {})",
                    self.expr(b, MaskContext::Modular),
                    bits - 1
                )
            }
        })
    }

    /// An expression in boolean context: a Lisp boolean, not the i32 0 or 1.
    fn cond(&self, e: &Expr) -> String {
        match e {
            Expr::Un(UnOp::I32Eqz | UnOp::I64Eqz, a) => self.not_cond(a),
            Expr::Bin(op, a, b) => match comparison(*op) {
                Some(rel) => {
                    let (ra, rb) = match self.eq_rewrite_operands(*op, a, b) {
                        Some(pair) => pair,
                        None => (self.masked(a), self.masked(b)),
                    };
                    rel_form(rel, &ra, &rb)
                }
                None => self.nonzero_test(e),
            },
            _ => self.nonzero_test(e),
        }
    }

    fn nonzero_test(&self, e: &Expr) -> String {
        match eq_const_rewrite(e, 0, ELISION_LIMIT) {
            Some((x, ctx, t)) => format!("(/= {} {t})", self.expr(x, ctx)),
            None => format!("(/= {} 0)", self.masked(e)),
        }
    }

    fn not_cond(&self, e: &Expr) -> String {
        match e {
            Expr::Un(UnOp::I32Eqz | UnOp::I64Eqz, a) => self.cond(a),
            Expr::Bin(op, ..) if comparison(*op).is_some() => format!("(not {})", self.cond(e)),
            _ => match eq_const_rewrite(e, 0, ELISION_LIMIT) {
                Some((x, ctx, t)) => format!("(= {} {t})", self.expr(x, ctx)),
                None => format!("(= {} 0)", self.masked(e)),
            },
        }
    }

    fn eq_rewrite_operands(&self, op: BinOp, a: &Expr, b: &Expr) -> Option<(String, String)> {
        use BinOp::*;
        if !matches!(op, I32Eq | I32Ne | I64Eq | I64Ne) {
            return None;
        }
        let (e, c) = match (a, b) {
            (Expr::I32Const(c), e) | (e, Expr::I32Const(c)) => (e, u64::from(*c)),
            (Expr::I64Const(c), e) | (e, Expr::I64Const(c)) => (e, *c),
            _ => return None,
        };
        let (x, ctx, t) = eq_const_rewrite(e, c, ELISION_LIMIT)?;
        Some((self.expr(x, ctx), t.to_string()))
    }

    fn un(&self, op: UnOp, a: &str, elide_mask: bool) -> String {
        use UnOp::*;
        let call = |unit: &str| format!("({} {a})", self.rt(unit));
        match op {
            I32Eqz | I64Eqz => format!("(if (= {a} 0) 1 0)"),
            I32Clz => call("i32-clz"),
            I32Ctz => call("i32-ctz"),
            I64Clz => call("i64-clz"),
            I64Ctz => call("i64-ctz"),
            I32Popcnt | I64Popcnt => format!("(logcount {a})"),
            F32Abs | F64Abs => format!("(abs {a})"),
            F32Neg | F64Neg => format!("(- {a})"),
            F32Ceil | F64Ceil => format!("(fceiling {a})"),
            F32Floor | F64Floor => format!("(ffloor {a})"),
            F32Trunc | F64Trunc => format!("(ftruncate {a})"),
            F32Nearest | F64Nearest => format!("(fround {a})"),
            F32Sqrt => format!("({} (sqrt {a}))", self.rt("f32")),
            F64Sqrt => format!("(sqrt {a})"),
            I32WrapI64 => mask32_unless(elide_mask, a.to_string()),
            I32TruncF32S | I32TruncF64S => format!(
                "(logand ({} {a} -2147483648 2147483647) {M32})",
                self.rt("trunc-checked")
            ),
            I32TruncF32U | I32TruncF64U => {
                format!("({} {a} 0 {M32})", self.rt("trunc-checked"))
            }
            I64TruncF32S | I64TruncF64S => format!(
                "(logand ({} {a} -9223372036854775808 9223372036854775807) {M64})",
                self.rt("trunc-checked")
            ),
            I64TruncF32U | I64TruncF64U => {
                format!("({} {a} 0 {M64})", self.rt("trunc-checked"))
            }
            I32TruncSatF32S | I32TruncSatF64S => format!(
                "(logand ({} {a} -2147483648 2147483647) {M32})",
                self.rt("trunc-sat")
            ),
            I32TruncSatF32U | I32TruncSatF64U => {
                format!("({} {a} 0 {M32})", self.rt("trunc-sat"))
            }
            I64TruncSatF32S | I64TruncSatF64S => format!(
                "(logand ({} {a} -9223372036854775808 9223372036854775807) {M64})",
                self.rt("trunc-sat")
            ),
            I64TruncSatF32U | I64TruncSatF64U => {
                format!("({} {a} 0 {M64})", self.rt("trunc-sat"))
            }
            I64ExtendI32S => format!("(logand ({} {a}) {M64})", self.rt("s32")),
            I64ExtendI32U => a.to_string(),
            F32ConvertI32S => format!("({} (float ({} {a})))", self.rt("f32"), self.rt("s32")),
            F32ConvertI32U => format!("({} (float {a}))", self.rt("f32")),
            F32ConvertI64S => format!("({} ({} {a}))", self.rt("cvt-f32-i"), self.rt("s64")),
            F32ConvertI64U => call("cvt-f32-i"),
            F64ConvertI32S => format!("(float ({} {a}))", self.rt("s32")),
            F64ConvertI32U | F64ConvertI64U => format!("(float {a})"),
            F64ConvertI64S => format!("(float ({} {a}))", self.rt("s64")),
            F32DemoteF64 => call("f32-demote"),
            // Every Emacs NaN is already quiet, so promotion changes no value.
            F64PromoteF32 => a.to_string(),
            I32ReinterpretF32 => call("f32-bits"),
            I64ReinterpretF64 => call("f64-bits"),
            F32ReinterpretI32 => call("f32-from-bits"),
            F64ReinterpretI64 => call("f64-from-bits"),
            I32Extend8S => call("i32-extend8-s"),
            I32Extend16S => call("i32-extend16-s"),
            I64Extend8S => call("i64-extend8-s"),
            I64Extend16S => call("i64-extend16-s"),
            I64Extend32S => call("i64-extend32-s"),
        }
    }

    fn bin(&self, op: BinOp, a: &str, b: &str, elide_mask: bool) -> String {
        use BinOp::*;
        if let Some(rel) = comparison(op) {
            return format!("(if {} 1 0)", rel_form(rel, a, b));
        }
        let call = |unit: &str| format!("({} {a} {b})", self.rt(unit));
        match op {
            I32Add => mask32_unless(elide_mask, format!("(+ {a} {b})")),
            I32Sub => mask32_unless(elide_mask, format!("(- {a} {b})")),
            I32Mul => mask32_unless(elide_mask, format!("(* {a} {b})")),
            I64Add => mask64_unless(elide_mask, format!("(+ {a} {b})")),
            I64Sub => mask64_unless(elide_mask, format!("(- {a} {b})")),
            I64Mul => mask64_unless(elide_mask, format!("(* {a} {b})")),
            I32DivS => call("i32-div-s"),
            I32DivU => call("i32-div-u"),
            I32RemS => call("i32-rem-s"),
            I32RemU => call("i32-rem-u"),
            I64DivS => call("i64-div-s"),
            I64DivU => call("i64-div-u"),
            I64RemS => call("i64-rem-s"),
            I64RemU => call("i64-rem-u"),
            I32And | I64And => format!("(logand {a} {b})"),
            I32Or | I64Or => format!("(logior {a} {b})"),
            I32Xor | I64Xor => format!("(logxor {a} {b})"),
            I32Shl => mask32_unless(elide_mask, format!("(ash {a} {b})")),
            I64Shl => mask64_unless(elide_mask, format!("(ash {a} {b})")),
            I32ShrU | I64ShrU => format!("(ash {a} {})", negate(b)),
            I32ShrS => mask32_unless(
                elide_mask,
                format!("(ash ({} {a}) {})", self.rt("s32"), negate(b)),
            ),
            I64ShrS => mask64_unless(
                elide_mask,
                format!("(ash ({} {a}) {})", self.rt("s64"), negate(b)),
            ),
            I32Rotl => call("i32-rotl"),
            I32Rotr => call("i32-rotr"),
            I64Rotl => call("i64-rotl"),
            I64Rotr => call("i64-rotr"),
            F32Add => format!("({} (+ {a} {b}))", self.rt("f32")),
            F32Sub => format!("({} (- {a} {b}))", self.rt("f32")),
            F32Mul => format!("({} (* {a} {b}))", self.rt("f32")),
            F32Div => format!("({} (/ {a} {b}))", self.rt("f32")),
            F64Add => format!("(+ {a} {b})"),
            F64Sub => format!("(- {a} {b})"),
            F64Mul => format!("(* {a} {b})"),
            F64Div => format!("(/ {a} {b})"),
            F32Min | F64Min => call("fmin"),
            F32Max | F64Max => call("fmax"),
            F32Copysign | F64Copysign => format!("(copysign {a} {b})"),
            _ => unreachable!("op {op:?} is a comparison, rendered by `rel_form`"),
        }
    }
}

/// The negated shift count: a literal folds, anything else is negated at run time.
fn negate(b: &str) -> String {
    match b.parse::<i64>() {
        Ok(v) => (-v).to_string(),
        Err(_) => format!("(- {b})"),
    }
}

/// A comparison as a Lisp boolean.
/// A signed view XORs the sign bit, which maps the signed order onto the unsigned one.
fn rel_form((r, view): (&str, CompareOperands), a: &str, b: &str) -> String {
    let r = match r {
        "==" => "=",
        "!=" => "/=",
        r => r,
    };
    match view {
        CompareOperands::Signed32 => {
            format!("({r} (logxor {a} 2147483648) (logxor {b} 2147483648))")
        }
        CompareOperands::Signed64 => {
            format!("({r} (logxor {a} 9223372036854775808) (logxor {b} 9223372036854775808))")
        }
        _ => format!("({r} {a} {b})"),
    }
}

/// Whether `stmt` emits any form.
/// A block or loop whose body emits nothing, and whose label nothing targets, emits nothing.
fn stmt_emits(stmt: &Stmt) -> bool {
    match stmt {
        Stmt::SourceLine(_) => false,
        Stmt::Block { label, body } | Stmt::Loop { label, body } => {
            label.referenced || body.iter().any(stmt_emits)
        }
        _ => true,
    }
}

/// Standard base64, the form `base64-decode-string` reads back into a unibyte string.
fn base64(data: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for (i, shift) in [18, 12, 6, 0].into_iter().enumerate() {
            if i <= chunk.len() {
                out.push(ALPHABET[((n >> shift) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

pub use dewasm_backend::WASI_PREVIEW1_FUNCTIONS;

#[cfg(test)]
mod units {
    use super::*;

    #[test]
    fn all_units_bundle() {
        let bundle = bundler().bundle_all(0).expect("bundle");
        assert!(bundle.contains("(defun Rt-trap"));
    }

    /// The runtime name a unit references, mapped to the unit defining it.
    /// `Rt-wasi-<name>` is `wasi/<name>`; any other `Rt-<name>` is `rt/<name>`.
    /// A name no unit defines is a variable or an error symbol of a prelude.
    fn unit_of(name: &str) -> Option<String> {
        let id = match name.strip_prefix("wasi-") {
            Some(rest) => format!("wasi/{rest}"),
            None => format!("rt/{name}"),
        };
        bundler().has_unit(&id).then_some(id)
    }

    #[test]
    fn declared_requires_cover_references() {
        let re = regex::Regex::new(r"Rt-([A-Za-z0-9_-]+)").unwrap();
        // A prelude names error symbols, each named like the function that signals it.
        for unit in bundler().units().filter(|u| !u.id.ends_with("/_prelude")) {
            let declared: BTreeSet<&str> = unit.requires.iter().map(String::as_str).collect();
            for cap in re.captures_iter(&unit.body) {
                let Some(id) = unit_of(&cap[1]) else { continue };
                if id == unit.id || id.ends_with("/_prelude") {
                    continue;
                }
                assert!(
                    declared.contains(id.as_str()),
                    "unit {} references {id} without `;; requires: {id}`",
                    unit.id
                );
            }
        }
    }

    #[test]
    fn base64_matches_the_standard_alphabet() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(&[0xff, 0xfe, 0x00, 0x01]), "//4AAQ==");
    }
}
