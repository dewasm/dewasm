//! Vim9 script backend: translates dewasm IR into one Vim9 script with its runtime inside.
//!
//! Lowering conventions:
//! - An i32 is masked-unsigned in a Vim number, a signed 64-bit integer that wraps.
//!   An i64 is that signed word itself, as in the Spinel backend.
//!   So an i64 `add`, `mul`, or `shl` is the host's operator.
//!   An unsigned reading has its own form.
//! - f32/f64 are Vim floats; an f32 result is re-rounded by `Rt_F32`.
//!   Vim cannot read the payload or the sign of a NaN, so every NaN is the positive quiet one.
//! - Every name is script-local: two scripts never share a function or a variable.
//!   The memory is a blob, grown in place by `extend`, so a module that imports it sees the growth.
//!   A read past its end fails with E979, which `Rt_Call` turns into the wasm trap.
//!   A write at its end would append to it, so a store checks its range first.
//! - Vim9 has no labels, and `break` and `continue` reach the innermost `while` only.
//!   A referenced loop is `while true`.
//!   A branch to the innermost loop is `continue`, and one to a label that ends with it is `break`.
//!   Any other branch sets the per-function register `br` to its label.
//!   Statements after a possible branch run under `if br == 0`.
//!   A `return` is the `return` of the `def`.
//! - Byte-scatter loops are fused, and invariant loads hoisted, by the shared passes.
//!
//! The runtime is composed from per-function units under `units/`, named with the prefix `Rt_`.

use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::sync::OnceLock;

use anyhow::Result;
use dewasm_backend::masking::{
    bin_operand_context, elides_mask, eq_const_rewrite, fold_and_chain, shift_count_mode,
    shift_width, un_operand_context, MaskContext, ShiftCountMode,
};
use dewasm_backend::{
    check_module_support, comparison, fuse, is_boolean, is_wasi_module, licm, module_name_error,
    type_key, wasi_bundled, Backend, CompareOperands, GenOptions, Mode, OutputFile, RuntimeBundler,
    RuntimeLinkage, RuntimeScope, SupportStatus,
};
use dewasm_core::feature::Feature;
use dewasm_core::ir::{
    BinOp, BrTarget, ElemItem, ElemKind, ExportKind, Expr, Func, FuncType, LoadOp, Module, Stmt,
    StoreOp, Temp, UnOp, ValType,
};

include!(concat!(env!("OUT_DIR"), "/units.rs"));

/// The runtime unit bundler for Vim9 script (see `crates/dewasm-backend-vim9/units/`).
pub fn bundler() -> &'static RuntimeBundler {
    static BUNDLER: OnceLock<RuntimeBundler> = OnceLock::new();
    BUNDLER.get_or_init(|| {
        RuntimeBundler::new(
            "#",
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

/// The runtime for the closure of `seeds`, as script-local definitions.
pub fn runtime(seeds: &BTreeSet<String>) -> Result<String> {
    bundler().bundle(seeds, 0)
}

/// The options every run of a script passes to Vim before `-S SCRIPT`.
/// No user settings, no saved history, no swap file, no X server, and Ex mode without a terminal.
pub const VIM_ARGS: [&str; 9] = ["-N", "-u", "NONE", "-i", "NONE", "-n", "-X", "-es", "-S"];

/// Locate a `vim` (>= 9.2) able to run generated scripts.
/// Honors `$DEWASM_VIM`, then `vim`.
/// The result is the executable Vim reports as `v:progpath`, not a launcher script around it.
/// A missing interpreter is a loud failure at the call site, not here.
pub fn find_vim() -> Option<std::path::PathBuf> {
    static VIM: OnceLock<Option<std::path::PathBuf>> = OnceLock::new();
    VIM.get_or_init(find_vim_uncached).clone()
}

fn find_vim_uncached() -> Option<std::path::PathBuf> {
    use std::path::PathBuf;
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(env) = std::env::var("DEWASM_VIM") {
        candidates.push(PathBuf::from(env));
    }
    candidates.push(PathBuf::from("vim"));
    for candidate in candidates {
        let Ok(out) = std::process::Command::new(&candidate)
            .args(&VIM_ARGS[..8])
            .args([
                "-c",
                "if v:version >= 902 | call writefile([v:progpath], '/dev/stdout') | endif",
                "-c",
                "qa!",
            ])
            .stdin(std::process::Stdio::null())
            .output()
        else {
            continue;
        };
        let path = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if !path.is_empty() {
            return Some(PathBuf::from(path));
        }
    }
    None
}

pub struct Vim9Backend;

impl Backend for Vim9Backend {
    fn name(&self) -> &str {
        "vim9"
    }

    fn file_extension(&self) -> &str {
        "vim"
    }

    fn has_wasi_p1(&self, name: &str) -> bool {
        name.starts_with(|c: char| c.is_ascii_lowercase())
            && bundler().has_unit(&format!("wasi/{name}"))
    }

    fn feature_status(&self, feature: Feature) -> SupportStatus {
        match feature {
            // Vim floats are IEEE doubles; f32 re-rounds through `Rt_F32`.
            Feature::Floats => SupportStatus::Supported,
            // A blob, a one-element list, and a list are shared by reference between scripts.
            Feature::ImportedGlobals
            | Feature::ImportedMemories
            | Feature::ImportedTables
            | Feature::MultipleTables
            | Feature::TableBulkOps => SupportStatus::Supported,
            _ => SupportStatus::Unsupported,
        }
    }

    fn generate(&self, module: &Module, opts: &GenOptions) -> Result<Vec<OutputFile>> {
        if opts.mode == Mode::Library {
            check_module_name(&opts.module_name)?;
        }
        if let RuntimeLinkage::Alias(_) = opts.runtime {
            anyhow::bail!(
                "the vim9 backend embeds its runtime in each script; it has no shared one"
            );
        }
        let mut extra_seeds = BTreeSet::new();
        if opts.mode == Mode::Standalone {
            extra_seeds.insert("rt/Trap".to_string());
        }
        let wasi = wasi_bundled(module, opts.default_wasi, bundler());
        let mut out = generate_inner(module, opts.default_wasi, &extra_seeds, opts.function_names)?;
        if opts.mode == Mode::Standalone {
            out.push('\n');
            out.push_str(&standalone_main(wasi));
        }
        Ok(vec![OutputFile {
            name: format!("{}.vim", opts.module_name),
            contents: out.into_bytes(),
        }])
    }
}

/// The program around a standalone module, run as `vim ... -S FILE -- ARGS...`.
/// The arguments after the first `--` of `v:argv` are the program's.
/// A leading run of `--dir` and `--env` flags sets up WASI; the rest is the guest's `argv[1..]`.
/// No directory can be preopened, so `--dir` flags are read and dropped.
/// An `--env` name given twice keeps its first position and its last value, as Wasmtime does.
/// It exits with the guest's `proc_exit` code, 134 on a trap, and 0 otherwise.
fn standalone_main(wasi: bool) -> String {
    let set_wasi = if wasi {
        "  Rt_wasi_args = [SCRIPT_NAME] + args[i :]\n  \
         Rt_wasi_env = mapnew(keys, (_, k) => env[k])\n"
    } else {
        ""
    };
    format!(
        r#"const SCRIPT_NAME = expand('<sfile>:t')

def Usage(flag: string)
  var want = flag == '--env' ? 'NAME[=VAL]' : 'HOST::GUEST'
  writefile([flag .. ' requires a ' .. want .. ' argument'], '/dev/stderr', 'a')
  cquit 1
enddef

def Main()
  var sep = index(v:argv, '--')
  var args = sep < 0 ? [] : v:argv[sep + 1 :]
  var keys: list<string> = []
  var env: dict<string> = {{}}
  var i = 0
  while i < len(args)
    var arg = args[i]
    if arg == '--'
      i += 1
      break
    endif
    var flag = arg == '--dir' || arg =~# '^--dir=' ? '--dir'
      : arg == '--env' || arg =~# '^--env=' ? '--env' : ''
    if flag == ''
      break
    endif
    var spec = ''
    if arg == flag
      if i + 1 >= len(args)
        Usage(flag)
      endif
      i += 1
      spec = args[i]
    else
      spec = arg[6 :]
    endif
    i += 1
    if flag == '--env'
      var key = matchstr(spec, '^[^=]*')
      var entry = ''
      if spec =~# '='
        entry = spec
      elseif getenv(key) != null
        entry = key .. '=' .. getenv(key)
      else
        continue
      endif
      if !has_key(env, key)
        keys->add(key)
      endif
      env[key] = entry
    endif
  endwhile
{set_wasi}  var code = 0
  try
    Instantiate()
    Invoke('_start')
  catch /^wasm exit: /
    code = str2nr(v:exception[11 :])
  catch /^wasm trap: /
    writefile(['trap: ' .. v:exception[11 :]], '/dev/stderr', 'a')
    code = 134
  endtry
  execute 'cquit ' .. code
enddef

Main()
"#
    )
}

/// The library-mode module name is the file's name without `.vim`, used unchanged.
/// `import './NAME.vim'` binds the script under that name, so it is an identifier.
fn check_module_name(name: &str) -> Result<()> {
    let ok = name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    if ok {
        Ok(())
    } else {
        Err(module_name_error(
            "vim9",
            name,
            "an identifier: [A-Za-z_] then [A-Za-z0-9_] (e.g. add, sqlite3_shell)",
        ))
    }
}

/// A Vim string literal.
/// A control character is a `\x` escape, so no line ending is ever converted.
/// Every other byte stands for itself; Vim reads a script without converting its encoding.
pub fn vim_string(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if (c as u32) < 0x20 || c == '\u{7f}' => {
                out.push_str(&format!("\\x{:02x}", c as u32))
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The module as one Vim9 script: its runtime, its state, its functions, and its API.
/// `extra_seeds` are runtime units included whether or not the module uses them.
pub fn generate_inner(
    module: &Module,
    default_wasi: bool,
    extra_seeds: &BTreeSet<String>,
    function_names: bool,
) -> Result<String> {
    check_module_support(&Vim9Backend, module)?;
    let gen = Gen {
        module,
        default_wasi,
        function_names,
        uses: RefCell::new(extra_seeds.clone()),
        br_var: Cell::new(false),
        bt_var: Cell::new(false),
        mv_var: Cell::new(false),
        ea_var: Cell::new(false),
        ev_var: Cell::new(false),
        tables: RefCell::new(Vec::new()),
        loop_depth: Cell::new(0),
        closures: RefCell::new(Vec::new()),
        in_closure: Cell::new(false),
        results: RefCell::new(Vec::new()),
        innermost: RefCell::new(None),
        br_labels: RefCell::new(BTreeSet::new()),
        leaf_labels: RefCell::new(BTreeSet::new()),
    };
    let body = gen.module_body();
    let mut uses = gen.uses.into_inner();
    uses.insert("rt/Call".to_string());
    let mut out = String::from("vim9script\n# Generated by dewasm. Do not edit.\n\n");
    out.push_str(&runtime(&uses)?);
    out.push('\n');
    out.push_str(&body);
    Ok(out)
}

/// A writer of lines, each starting with the spaces of its depth.
struct VimWriter {
    buf: String,
    indent: usize,
}

impl VimWriter {
    fn new(indent: usize) -> Self {
        VimWriter {
            buf: String::new(),
            indent,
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
    }

    /// A line that opens a block: the lines after it are one level deeper.
    fn open(&mut self, s: impl AsRef<str>) {
        self.line(s);
        self.indent += 1;
    }

    /// A line that ends a block, such as `endif`.
    fn close(&mut self, s: impl AsRef<str>) {
        self.indent -= 1;
        self.line(s);
    }

    /// A line between two blocks of one statement, such as `else`.
    fn middle(&mut self, s: impl AsRef<str>) {
        self.indent -= 1;
        self.line(s);
        self.indent += 1;
    }

    fn finish(self) -> String {
        self.buf
    }
}

const M32: &str = "4294967295";

/// A Vim number is a signed 64-bit word.
/// An exposed i32 intermediate under this bound never wraps.
const ELISION_LIMIT: i128 = 1 << 62;

fn elide(ctx: MaskContext, e: &Expr) -> bool {
    elides_mask(e, ctx, ELISION_LIMIT)
}

/// The Vim type of a wasm value type.
fn vim_type(ty: ValType) -> &'static str {
    match ty {
        ValType::I32 | ValType::I64 => "number",
        ValType::F32 | ValType::F64 => "float",
        _ => "any",
    }
}

/// The loops a `def` holds around a statement before the next one goes to a nested `def`.
/// Vim refuses an 11th (E1306); 8 leaves room for the loops a later Vim may count differently.
const MAX_LOOP_DEPTH: usize = 8;

/// The Vim type of a function's results: one value, or a list of several.
fn result_type(results: &[ValType]) -> &'static str {
    match results {
        [t] => vim_type(*t),
        _ => "list<any>",
    }
}

fn result_zero(results: &[ValType]) -> String {
    match results {
        [t] => zero(*t).to_string(),
        ts => format!(
            "[{}]",
            ts.iter().map(|t| zero(*t)).collect::<Vec<_>>().join(", ")
        ),
    }
}

fn zero(ty: ValType) -> &'static str {
    match ty {
        ValType::I32 | ValType::I64 => "0",
        ValType::F32 | ValType::F64 => "0.0",
        _ => "null",
    }
}

/// The variable of a temp: one per depth and Vim type, since a variable has one type.
fn temp(t: Temp) -> String {
    let kind = match t.ty {
        ValType::I32 | ValType::I64 => "s",
        ValType::F32 | ValType::F64 => "x",
        _ => "r",
    };
    format!("{kind}{}", t.depth)
}

/// A signed word as a Vim literal.
/// The lowest word has no literal, since `-` applies to its magnitude.
fn word(v: i64) -> String {
    if v == i64::MIN {
        "v:numbermin".to_string()
    } else if v < 0 {
        format!("({v})")
    } else {
        v.to_string()
    }
}

/// The signed word congruent to `v` modulo 2^64.
fn word_of(v: i128) -> String {
    word(v as u64 as i64)
}

/// A Vim float literal for a double.
/// A literal needs digits on both sides of its point, and Vim has none for infinity or NaN.
fn f64_literal(bits: u64) -> String {
    let v = f64::from_bits(bits);
    if v.is_nan() {
        return "Rt_NAN".to_string();
    }
    if v.is_infinite() {
        return if v < 0.0 { "Rt_NINF" } else { "Rt_INF" }.to_string();
    }
    let s = format!("{v:?}");
    let s = match s.split_once('e') {
        Some((m, e)) if !m.contains('.') => format!("{m}.0e{e}"),
        _ => s,
    };
    if s.starts_with('-') {
        format!("({s})")
    } else {
        s
    }
}

fn f32_literal(bits: u32) -> String {
    f64_literal(f64::from(f32::from_bits(bits)).to_bits())
}

fn mask32_unless(elide: bool, e: String) -> String {
    if elide {
        e
    } else {
        format!("and({e}, {M32})")
    }
}

/// The shift `op` of the rendered operand `a` by a count that reduces to 0.
fn unshifted(op: BinOp, a: String, elide_mask: bool) -> String {
    match op {
        BinOp::I32Shl if !elide_mask => format!("and({a}, {M32})"),
        _ => a,
    }
}

/// The literal value of an integer constant, as Vim holds it.
fn int_const(e: &Expr) -> Option<i64> {
    match e {
        Expr::I32Const(v) => Some(i64::from(*v)),
        Expr::I64Const(v) => Some(*v as i64),
        _ => None,
    }
}

struct Gen<'a> {
    module: &'a Module,
    default_wasi: bool,
    function_names: bool,
    uses: RefCell<BTreeSet<String>>,
    /// Whether the function being rendered reads or writes the branch register `br`.
    br_var: Cell<bool>,
    /// Whether the function being rendered holds a `br_table` index in `bt`.
    bt_var: Cell<bool>,
    /// Whether the function being rendered took several results from a call.
    mv_var: Cell<bool>,
    /// Whether the function being rendered holds a store's address in `ea`.
    ea_var: Cell<bool>,
    /// Whether the function being rendered holds a store's value in `ev`.
    ev_var: Cell<bool>,
    /// The label lists of the `br_table`s, script-level constants `bt0`, `bt1`, ...
    tables: RefCell<Vec<String>>,
    /// The number of `while` loops around the statement being rendered, in its `def`.
    loop_depth: Cell<usize>,
    /// The nested `def`s of the function being rendered, each holding one deep loop.
    closures: RefCell<Vec<String>>,
    /// Whether the statement being rendered sits in one of those nested `def`s.
    in_closure: Cell<bool>,
    /// The result types of the function being rendered.
    results: RefCell<Vec<ValType>>,
    /// The innermost `while` around the statement being rendered, in its `def`.
    /// It is the loop's label and the labels whose end is where the `while` ends.
    innermost: RefCell<Option<(u32, Vec<u32>)>>,
    /// The labels a branch of the function being rendered sets `br` to.
    br_labels: RefCell<BTreeSet<u32>>,
    /// The labels the leaf statement being rendered sets `br` to.
    leaf_labels: RefCell<BTreeSet<u32>>,
}

impl<'a> Gen<'a> {
    fn use_unit(&self, id: &str) {
        self.uses.borrow_mut().insert(id.to_string());
    }

    /// Reference the runtime function of unit `rt/<name>`.
    fn rt(&self, name: &str) -> String {
        self.use_unit(&format!("rt/{name}"));
        format!("Rt_{name}")
    }

    fn func_name(&self, func_idx: u32) -> String {
        if (func_idx as usize) < self.module.imported_funcs.len() {
            return format!("Imp{func_idx}");
        }
        let suffix =
            dewasm_backend::function_name_suffix(self.module, func_idx, self.function_names);
        format!("F{func_idx}{suffix}")
    }

    /// Whether global `idx` is a one-element list another script can share.
    fn global_is_cell(&self, idx: u32) -> bool {
        (idx as usize) < self.module.imported_globals.len()
            || self
                .module
                .exports
                .iter()
                .any(|e| matches!(e.kind, ExportKind::Global(g) if g == idx))
    }

    fn global(&self, idx: u32) -> String {
        if self.global_is_cell(idx) {
            format!("g{idx}[0]")
        } else {
            format!("g{idx}")
        }
    }

    fn global_type(&self, idx: u32) -> ValType {
        let m = self.module;
        match m.imported_globals.get(idx as usize) {
            Some(g) => g.ty,
            None => m.globals[idx as usize - m.imported_globals.len()].ty,
        }
    }

    fn type_key(&self, ty: &FuncType) -> String {
        format!("'{}'", type_key(ty, dewasm_backend::val_name))
    }

    fn module_body(&self) -> String {
        let m = self.module;
        let mut funcs = String::new();
        for (i, func) in transformed_funcs(m).iter().enumerate() {
            let idx = m.num_imported_funcs() + i as u32;
            funcs.push('\n');
            funcs.push_str(&self.function(idx, func));
        }
        let instance = self.instance();

        let mut w = VimWriter::new(0);
        w.line("var mem: blob = 0z");
        w.line("var memmax: number = 65536");
        for i in 0..m.imported_funcs.len() {
            w.line(format!("var Imp{i}: func"));
        }
        let nglobals = m.imported_globals.len() + m.globals.len();
        for idx in 0..nglobals as u32 {
            if self.global_is_cell(idx) {
                w.line(format!("var g{idx}: list<any> = [null]"));
            } else {
                let ty = self.global_type(idx);
                w.line(format!("var g{idx}: {} = {}", vim_type(ty), zero(ty)));
            }
        }
        for i in 0..m.imported_tables.len() + m.tables.len() {
            w.line(format!("var t{i}: list<any> = []"));
        }
        for i in 0..m.datas.len() {
            w.line(format!("var d{i}: blob = 0z"));
        }
        for i in 0..m.elems.len() {
            w.line(format!("var e{i}: list<any> = []"));
        }
        for (i, labels) in self.tables.borrow().iter().enumerate() {
            w.line(format!("const bt{i}: list<number> = [{labels}]"));
        }
        let mut out = w.finish();
        out.push_str(&funcs);
        out.push('\n');
        out.push_str(&instance);
        out
    }

    fn instance(&self) -> String {
        let m = self.module;
        let mut w = VimWriter::new(0);
        w.open("def Init(imports: dict<any>): any");
        w.line("var V: any = null");
        w.line("var wasi = false");
        let import = |w: &mut VimWriter, kind: &str, module: &str, name: &str| {
            w.line(format!(
                "V = {}(imports, {}, {}, '{kind}')",
                self.rt("Import"),
                vim_string(module),
                vim_string(name)
            ));
        };
        let missing = |w: &mut VimWriter, module: &str, name: &str| {
            w.open("if type(V) == v:t_none");
            w.line(format!(
                "{}({})",
                self.rt("LinkError"),
                vim_string(&format!("missing import {module}.{name}"))
            ));
            w.close("endif");
        };
        let mut wasi = false;
        for (i, import_def) in m.imported_funcs.iter().enumerate() {
            import(&mut w, "func", &import_def.module, &import_def.name);
            if is_wasi_module(&import_def.module) && self.default_wasi {
                let unit = format!("wasi/{}", import_def.name);
                let fallback = if bundler().has_unit(&unit) {
                    self.use_unit(&unit);
                    wasi = true;
                    format!("Rt_Wasi_{}", import_def.name)
                } else {
                    // ENOSYS: the bundled WASI does not implement this function.
                    self.use_unit("wasi/Enosys");
                    "Rt_Wasi_Enosys".to_string()
                };
                w.open("if type(V) == v:t_none");
                w.line(format!("V = {fallback}"));
                if wasi {
                    w.line("wasi = true");
                }
                w.close("endif");
            } else {
                missing(&mut w, &import_def.module, &import_def.name);
            }
            w.line(format!("Imp{i} = V"));
        }
        if let Some(mem) = &m.imported_memory {
            import(&mut w, "memory", &mem.module, &mem.name);
            missing(&mut w, &mem.module, &mem.name);
            w.line("mem = V.data");
            w.line("memmax = V.max");
        } else if let Some(mem) = &m.memory {
            w.line(format!("mem = repeat(0z00, {})", mem.min_pages * 65536));
            w.line(format!("memmax = {}", mem.max_pages.unwrap_or(65536)));
        }
        if wasi {
            // The bundled WASI reads this instance's memory only once an import falls back.
            w.open("if wasi");
            w.line("Rt_wasi_mem = mem");
            w.close("endif");
        }
        for (i, g) in m.imported_globals.iter().enumerate() {
            import(&mut w, "global", &g.module, &g.name);
            missing(&mut w, &g.module, &g.name);
            w.line(format!("g{i} = V"));
        }
        for (i, t) in m.imported_tables.iter().enumerate() {
            import(&mut w, "table", &t.module, &t.name);
            missing(&mut w, &t.module, &t.name);
            w.line(format!("t{i} = V"));
        }
        for (i, g) in m.globals.iter().enumerate() {
            let idx = (m.imported_globals.len() + i) as u32;
            let value = self.masked(&g.init);
            if self.global_is_cell(idx) {
                w.line(format!("g{idx} = [{value}]"));
            } else {
                w.line(format!("g{idx} = {value}"));
            }
        }
        for (i, t) in m.tables.iter().enumerate() {
            let idx = m.imported_tables.len() + i;
            w.line(format!("t{idx} = repeat([null], {})", t.min));
        }
        for (i, elem) in m.elems.iter().enumerate() {
            let items: Vec<String> = elem
                .items
                .iter()
                .map(|item| match item {
                    ElemItem::Func(f) => format!(
                        "[{}, {}]",
                        self.type_key(m.func_type(*f)),
                        self.func_name(*f)
                    ),
                    ElemItem::Null => "null".to_string(),
                    ElemItem::Global(g) => self.global(*g),
                })
                .collect();
            match &elem.kind {
                ElemKind::Declared => {}
                ElemKind::Passive => w.line(format!("e{i} = [{}]", items.join(", "))),
                ElemKind::Active {
                    table_index,
                    offset,
                } => {
                    w.line(format!(
                        "{}(t{table_index}, {}, [{}], 0, {})",
                        self.rt("TableInit"),
                        self.masked(offset),
                        items.join(", "),
                        elem.items.len()
                    ));
                }
            }
        }
        for (i, data) in m.datas.iter().enumerate() {
            match &data.offset {
                None => {
                    w.line(format!("d{i} = 0z"));
                    for chunk in data.data.chunks(DATA_CHUNK) {
                        w.line(format!("d{i} += {}", blob_literal(chunk)));
                    }
                }
                Some(offset) => {
                    // The whole segment is checked first, so a trap writes none of it.
                    w.line(format!("V = {}", self.masked(offset)));
                    w.line(format!(
                        "{}(mem, V, {})",
                        self.rt("MemCheck"),
                        data.data.len()
                    ));
                    for (k, chunk) in data.data.chunks(DATA_CHUNK).enumerate() {
                        w.line(format!(
                            "{}(mem, V + {}, {}, 0, {})",
                            self.rt("MemInit"),
                            k * DATA_CHUNK,
                            blob_literal(chunk),
                            chunk.len()
                        ));
                    }
                }
            }
        }
        if let Some(start) = m.start {
            w.line(format!("{}()", self.func_name(start)));
        }
        w.line("return null");
        w.close("enddef");
        w.line("");

        w.line("# Instantiate the module; IMPORTS maps a module name to a provider.");
        w.line("# The result is always null, so a lambda can return it.");
        w.open("export def Instantiate(imports: dict<any> = {}): any");
        w.line(format!("return {}(Init, [imports])", self.rt("Call")));
        w.close("enddef");
        w.line("");

        // Every export by name: a function, a global's cell, a table, or the memory.
        // A module importing from this one takes these values unchanged.
        w.open("export def Export(name: string): any");
        for export in &m.exports {
            let value = match export.kind {
                ExportKind::Func(f) => self.func_name(f),
                ExportKind::Global(g) => format!("g{g}"),
                ExportKind::Table(t) => format!("t{t}"),
                ExportKind::Memory => "{data: mem, max: memmax}".to_string(),
                // Exception handling is declared unsupported, so no tag reaches here.
                ExportKind::Tag(_) => "null".to_string(),
            };
            w.open(format!("if name == {}", vim_string(&export.name)));
            w.line(format!("return {value}"));
            w.close("endif");
        }
        w.line("return null");
        w.close("enddef");
        w.line("");

        w.open("def Dispatch(name: string, args: list<any>): any");
        for export in &m.exports {
            let ExportKind::Func(f) = export.kind else {
                continue;
            };
            let ty = m.func_type(f);
            let args: Vec<String> = (0..ty.params.len()).map(|i| format!("args[{i}]")).collect();
            let call = format!("{}({})", self.func_name(f), args.join(", "));
            w.open(format!("if name == {}", vim_string(&export.name)));
            if ty.results.is_empty() {
                w.line(call);
                w.line("return null");
            } else {
                w.line(format!("return {call}"));
            }
            w.close("endif");
        }
        w.line(format!(
            "{}('no exported function ' .. name)",
            self.rt("LinkError")
        ));
        w.line("return null");
        w.close("enddef");
        w.line("");

        w.line("# Call the exported function NAME with ARGS.");
        w.open("export def Invoke(name: string, ...args: list<any>): any");
        w.line(format!(
            "return {}(Dispatch, [name, args])",
            self.rt("Call")
        ));
        w.close("enddef");
        w.line("");
        w.open("export def GlobalGet(name: string): any");
        w.line("return Export(name)[0]");
        w.close("enddef");
        w.finish()
    }

    fn function(&self, idx: u32, func: &Func) -> String {
        let ty = &self.module.types[func.type_idx as usize];
        self.br_var.set(false);
        self.bt_var.set(false);
        self.mv_var.set(false);
        self.ea_var.set(false);
        self.ev_var.set(false);
        self.closures.borrow_mut().clear();
        self.br_labels.borrow_mut().clear();
        *self.results.borrow_mut() = ty.results.clone();
        // A `def` cannot assign to its arguments, so an assigned parameter gets a local copy.
        let mut assigned = BTreeSet::new();
        Stmt::any(&func.body, &mut |s| {
            if let Stmt::LocalSet { idx, .. } = s {
                assigned.insert(*idx);
            }
            false
        });
        let mut bw = VimWriter::new(1);
        let mut guarded = false;
        let mut ret = false;
        self.emit_seq(&mut bw, &func.body, &mut guarded, &mut ret, &[]);
        let body = bw.finish();

        let params: Vec<String> = ty
            .params
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let name = if assigned.contains(&(i as u32)) {
                    "a"
                } else {
                    "l"
                };
                format!("{name}{i}: {}", vim_type(*t))
            })
            .collect();
        let result = match ty.results.as_slice() {
            [] => String::new(),
            ts => format!(": {}", result_type(ts)),
        };
        let mut w = VimWriter::new(0);
        w.open(format!(
            "def {}({}){result}",
            self.func_name(idx),
            params.join(", ")
        ));
        for (i, t) in ty.params.iter().enumerate() {
            if assigned.contains(&(i as u32)) {
                w.line(format!("var l{i}: {} = a{i}", vim_type(*t)));
            }
        }
        for (k, t) in func.locals.iter().enumerate() {
            w.line(format!(
                "var l{}: {} = {}",
                ty.params.len() + k,
                vim_type(*t),
                zero(*t)
            ));
        }
        let mut temps: BTreeSet<String> = BTreeSet::new();
        for t in &func.temps {
            let name = temp(*t);
            if temps.insert(name.clone()) {
                w.line(format!("var {name}: {} = {}", vim_type(t.ty), zero(t.ty)));
            }
        }
        if self.br_var.get() {
            w.line("var br = 0");
        }
        if self.bt_var.get() {
            w.line("var bt = 0");
        }
        if self.mv_var.get() {
            w.line("var mv: list<any> = []");
        }
        if self.ea_var.get() {
            w.line("var ea = 0");
        }
        if self.ev_var.get() {
            w.line("var ev = 0");
        }
        let closures = self.closures.take();
        if !closures.is_empty() {
            w.line(format!(
                "var rv: {} = {}",
                result_type(&ty.results),
                result_zero(&ty.results)
            ));
        }
        let mut out = w.finish();
        for closure in closures {
            out.push_str(&closure);
        }
        out.push_str(&body);
        if !ret && !ty.results.is_empty() {
            // Only a path the guest never takes falls off the end of a function with results.
            out.push_str(&format!("  return {}\n", result_zero(&ty.results)));
        }
        out.push_str("enddef\n");
        out
    }

    /// The value a `return` of `values` yields: one value, a list of several, or none.
    fn return_value(&self, values: &[Expr]) -> Option<String> {
        match values {
            [] => None,
            [v] => Some(self.masked(v)),
            vs => Some(format!(
                "[{}]",
                vs.iter()
                    .map(|v| self.masked(v))
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
        }
    }

    /// Emit a `return` of `values`.
    /// Inside a nested `def`, it stores the values in `rv` and returns `true` to its caller.
    fn emit_return(&self, w: &mut VimWriter, values: &[Expr]) {
        let value = self.return_value(values);
        if self.in_closure.get() {
            if let Some(v) = value {
                w.line(format!("rv = {v}"));
            }
            w.line("return true");
        } else {
            match value {
                Some(v) => w.line(format!("return {v}")),
                None => w.line("return"),
            }
        }
    }

    /// Emit a loop as the nested `def` `LoopN`, and the call of it.
    /// A `def` holds at most 10 nested loops (E1306), and the nested `def` counts from 0 again.
    /// It is defined at the top of the function, so it shares the function's variables.
    /// It returns `true` when the guest returned, with the values in `rv`.
    fn emit_loop_closure(
        &self,
        w: &mut VimWriter,
        label: u32,
        body: &[Stmt],
        exits: &[u32],
    ) -> BTreeSet<u32> {
        let name = format!("Loop{}", label);
        let mut cw = VimWriter::new(1);
        cw.open(format!("def {name}(): bool"));
        let outer = (self.loop_depth.replace(0), self.in_closure.replace(true));
        let inner = self.emit_while(&mut cw, label, body, exits);
        self.loop_depth.set(outer.0);
        self.in_closure.set(outer.1);
        cw.line("return false");
        cw.close("enddef");
        self.closures.borrow_mut().push(cw.finish());
        w.open(format!("if {name}()"));
        if self.in_closure.get() {
            w.line("return true");
        } else if self.results.borrow().is_empty() {
            w.line("return");
        } else {
            w.line("return rv");
        }
        w.close("endif");
        inner
    }

    /// Emit a referenced loop as `while true`.
    /// A branch to the loop is `continue`, and one to a label in `exits` is `break`.
    /// A branch from a nested `while` sets `br` instead.
    /// The loop then repeats while `br` is its label.
    fn emit_while(
        &self,
        w: &mut VimWriter,
        label: u32,
        body: &[Stmt],
        exits: &[u32],
    ) -> BTreeSet<u32> {
        self.loop_depth.set(self.loop_depth.get() + 1);
        let outer = self.innermost.replace(Some((label, exits.to_vec())));
        w.open("while true");
        let mut inner_guarded = false;
        let mut body_ret = false;
        let inner = self.emit_seq(w, body, &mut inner_guarded, &mut body_ret, &[]);
        if !body_ret {
            if self.br_labels.borrow().contains(&label) {
                w.open(format!("if br != {label}"));
                w.line("break");
                w.close("endif");
                w.line("br = 0");
            } else {
                w.line("break");
            }
        }
        w.close("endwhile");
        self.innermost.replace(outer);
        self.loop_depth.set(self.loop_depth.get() - 1);
        inner
    }

    /// Emit a statement sequence, threading `guarded` and `ret`.
    /// `guarded` says whether a preceding statement may have left a branch pending in `br`.
    /// A guarded run of statements sits inside one `if br == 0`.
    /// A statement that can leave `br` set closes it; the next statement opens a new one.
    /// `ret` says whether every path through the current Vim block has returned.
    /// Vim refuses a statement after that point (E1095), so the rest of the sequence is dropped.
    /// A `break` or `continue` also ends the paths through it, so it counts as a return here.
    /// `tail` holds the labels whose end is where the sequence ends.
    /// Returns the labels the sequence sets `br` to without binding them.
    fn emit_seq(
        &self,
        w: &mut VimWriter,
        stmts: &[Stmt],
        guarded: &mut bool,
        ret: &mut bool,
        tail: &[u32],
    ) -> BTreeSet<u32> {
        let mut free = BTreeSet::new();
        let mut open = false;
        let mut guard_ret = false;
        let last = stmts.iter().rposition(stmt_emits);
        for (i, stmt) in stmts.iter().enumerate() {
            let at_end: &[u32] = if Some(i) == last { tail } else { &[] };
            let with = |label: u32| -> Vec<u32> {
                let mut labels = at_end.to_vec();
                labels.push(label);
                labels
            };
            if *ret || guard_ret {
                break;
            }
            if let Stmt::SourceLine(pos) = stmt {
                let file = &self.module.debug_files[pos.file as usize];
                w.line(format!("# {file}:{}", pos.line));
                continue;
            }
            if !stmt_emits(stmt) {
                continue;
            }
            if *guarded && !open {
                self.br_var.set(true);
                w.open("if br == 0");
                open = true;
            }
            let r: &mut bool = if open { &mut guard_ret } else { &mut *ret };
            let may_set = match stmt {
                Stmt::Block { label, body } => {
                    let mut inner_guarded = false;
                    let mut inner = self.emit_seq(w, body, &mut inner_guarded, r, &with(label.id));
                    if !*r {
                        self.marker(w, label.id);
                    }
                    inner.remove(&label.id);
                    let escapes = !inner.is_empty();
                    free.extend(inner);
                    escapes
                }
                Stmt::Loop { label, body } => {
                    let mut inner = if !label.referenced {
                        let mut inner_guarded = false;
                        self.emit_seq(w, body, &mut inner_guarded, r, at_end)
                    } else if self.loop_depth.get() >= MAX_LOOP_DEPTH {
                        self.emit_loop_closure(w, label.id, body, at_end)
                    } else {
                        self.emit_while(w, label.id, body, at_end)
                    };
                    inner.remove(&label.id);
                    let escapes = !inner.is_empty();
                    free.extend(inner);
                    escapes
                }
                Stmt::If {
                    label,
                    cond,
                    then,
                    els,
                } => {
                    w.open(format!("if {}", self.cond(cond)));
                    let (mut tg, mut tr) = (false, false);
                    let ends = with(label.id);
                    let mut inner = self.emit_seq(w, then, &mut tg, &mut tr, &ends);
                    let mut er = false;
                    if els.iter().any(stmt_emits) {
                        w.middle("else");
                        let mut eg = false;
                        inner.extend(self.emit_seq(w, els, &mut eg, &mut er, &ends));
                    }
                    w.close("endif");
                    *r = tr && er;
                    if !*r {
                        self.marker(w, label.id);
                    }
                    inner.remove(&label.id);
                    let escapes = !inner.is_empty();
                    free.extend(inner);
                    escapes
                }
                _ => {
                    self.leaf_labels.borrow_mut().clear();
                    *r = self.simple_stmt(w, stmt);
                    let set = self.leaf_labels.take();
                    let may_set = !set.is_empty();
                    free.extend(set);
                    may_set
                }
            };
            if may_set {
                *guarded = true;
                if open {
                    w.close("endif");
                    open = false;
                    guard_ret = false;
                }
            }
        }
        if open {
            w.close("endif");
        }
        free
    }

    /// The end of a block or `if` whose label a branch sets `br` to: the branch is complete there.
    fn marker(&self, w: &mut VimWriter, label: u32) {
        if !self.br_labels.borrow().contains(&label) {
            return;
        }
        w.open(format!("if br == {label}"));
        w.line("br = 0");
        w.close("endif");
    }

    /// Emit a branch; returns whether it leaves the current `while` or function.
    fn branch(&self, w: &mut VimWriter, target: &BrTarget) -> bool {
        match target {
            BrTarget::Return { values } => {
                self.emit_return(w, values);
                true
            }
            BrTarget::Label { label, assigns, .. } => {
                for (dst, src) in assigns {
                    w.line(format!("{} = {}", temp(*dst), temp(*src)));
                }
                match &*self.innermost.borrow() {
                    Some((l, _)) if l == label => {
                        w.line("continue");
                        return true;
                    }
                    Some((_, exits)) if exits.contains(label) => {
                        w.line("break");
                        return true;
                    }
                    _ => {}
                }
                self.set_br(*label);
                w.line(format!("br = {label}"));
                false
            }
        }
    }

    /// Record that a branch sets `br` to `label`.
    fn set_br(&self, label: u32) {
        self.br_var.set(true);
        self.br_labels.borrow_mut().insert(label);
        self.leaf_labels.borrow_mut().insert(label);
    }

    /// Emit a statement that holds no statement sequence.
    /// Returns whether every path through it returns.
    fn simple_stmt(&self, w: &mut VimWriter, stmt: &Stmt) -> bool {
        match stmt {
            Stmt::Assign { dst, expr } => {
                w.line(format!("{} = {}", temp(*dst), self.masked(expr)));
            }
            Stmt::LocalSet { idx, expr } => {
                w.line(format!("l{idx} = {}", self.masked(expr)));
            }
            Stmt::GlobalSet { idx, expr } => {
                w.line(format!("{} = {}", self.global(*idx), self.masked(expr)));
            }
            Stmt::Store {
                op,
                addr,
                value,
                offset,
            } => self.store(w, *op, addr, value, *offset),
            Stmt::Br(target) => return self.branch(w, target),
            Stmt::BrIf { cond, target } => {
                w.open(format!("if {}", self.cond(cond)));
                self.branch(w, target);
                w.close("endif");
            }
            Stmt::BrTable {
                index,
                targets,
                default,
            } => return self.br_table(w, index, targets, default),
            Stmt::Return { values } => {
                self.emit_return(w, values);
                return true;
            }
            Stmt::Call {
                func,
                args,
                results,
            } => {
                let args: Vec<String> = args.iter().map(|a| self.masked(a)).collect();
                let call = format!("{}({})", self.func_name(*func), args.join(", "));
                self.assign_results(w, results, call);
            }
            Stmt::CallIndirect {
                type_idx,
                table_index,
                index,
                args,
                results,
            } => {
                let args: Vec<String> = args.iter().map(|a| self.masked(a)).collect();
                let call = format!(
                    "{}(t{table_index}, {}, {})({})",
                    self.rt("TableFunc"),
                    self.masked(index),
                    self.type_key(&self.module.types[*type_idx as usize]),
                    args.join(", ")
                );
                self.assign_results(w, results, call);
            }
            Stmt::MemoryGrow { dst, delta } => {
                w.line(format!(
                    "{} = {}(mem, memmax, {})",
                    temp(*dst),
                    self.rt("MemGrow"),
                    self.masked(delta)
                ));
            }
            Stmt::MemoryCopy { dst, src, len } => {
                w.line(format!(
                    "{}(mem, {}, {}, {})",
                    self.rt("MemCopy"),
                    self.masked(dst),
                    self.masked(src),
                    self.masked(len)
                ));
            }
            Stmt::MemoryFill { dst, val, len } => {
                w.line(format!(
                    "{}(mem, {}, {}, {})",
                    self.rt("MemFill"),
                    self.masked(dst),
                    self.masked(val),
                    self.masked(len)
                ));
            }
            Stmt::MemoryInit { seg, dst, src, len } => {
                w.line(format!(
                    "{}(mem, {}, d{seg}, {}, {})",
                    self.rt("MemInit"),
                    self.masked(dst),
                    self.masked(src),
                    self.masked(len)
                ));
            }
            Stmt::DataDrop { seg } => w.line(format!("d{seg} = 0z")),
            Stmt::TableInit {
                seg,
                table_index,
                dst,
                src,
                len,
            } => {
                w.line(format!(
                    "{}(t{table_index}, {}, e{seg}, {}, {})",
                    self.rt("TableInit"),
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
                    "{}(t{dst_table}, t{src_table}, {}, {}, {})",
                    self.rt("TableCopy"),
                    self.masked(dst),
                    self.masked(src),
                    self.masked(len)
                ));
            }
            Stmt::ElemDrop { seg } => w.line(format!("e{seg} = []")),
            Stmt::Unreachable => {
                w.line(format!("{}('unreachable')", self.rt("Trap")));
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
        false
    }

    /// A `br_table` whose targets are all plain labels reads `br` from a constant list.
    /// Otherwise it is an `if` chain over the index; it returns when every branch returns.
    fn br_table(
        &self,
        w: &mut VimWriter,
        index: &Expr,
        targets: &[BrTarget],
        default: &BrTarget,
    ) -> bool {
        if targets.is_empty() {
            return self.branch(w, default);
        }
        let label_of = |t: &BrTarget| match t {
            BrTarget::Label { label, assigns, .. } if assigns.is_empty() => Some(*label),
            _ => None,
        };
        let idx = match index {
            Expr::Temp(_) | Expr::LocalGet(_) => self.masked(index),
            _ => {
                self.bt_var.set(true);
                w.line(format!("bt = {}", self.masked(index)));
                "bt".to_string()
            }
        };
        let labels: Option<Vec<u32>> = targets.iter().map(label_of).collect();
        if let (Some(labels), Some(def)) = (labels, label_of(default)) {
            for label in labels.iter().chain([&def]) {
                self.set_br(*label);
            }
            let mut tables = self.tables.borrow_mut();
            let list = labels
                .iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(", ");
            let id = match tables.iter().position(|t| *t == list) {
                Some(id) => id,
                None => {
                    tables.push(list);
                    tables.len() - 1
                }
            };
            w.line(format!(
                "br = {idx} < {} ? bt{id}[{idx}] : {def}",
                labels.len()
            ));
            return false;
        }
        let mut all_return = true;
        for (k, target) in targets.iter().enumerate() {
            if k == 0 {
                w.open(format!("if {idx} == 0"));
            } else {
                w.middle(format!("elseif {idx} == {k}"));
            }
            all_return &= self.branch(w, target);
        }
        w.middle("else");
        all_return &= self.branch(w, default);
        w.close("endif");
        all_return
    }

    fn assign_results(&self, w: &mut VimWriter, results: &[Temp], call: String) {
        match results {
            [] => w.line(call),
            [r] => w.line(format!("{} = {call}", temp(*r))),
            rs => {
                self.mv_var.set(true);
                w.line(format!("mv = {call}"));
                for (i, r) in rs.iter().enumerate() {
                    w.line(format!("{} = mv[{i}]", temp(*r)));
                }
            }
        }
    }

    /// The effective address of a memory access: the base plus the static offset.
    fn address(&self, addr: &Expr, offset: u64) -> String {
        if offset == 0 {
            return self.masked(addr);
        }
        if let Expr::I32Const(base) = addr {
            return (u64::from(*base) + offset).to_string();
        }
        format!("({} + {offset})", self.masked(addr))
    }

    /// The addresses of the `n` bytes of an access, when its base is a variable or a constant.
    /// Such a base costs little to evaluate once for each byte.
    fn byte_addresses(&self, addr: &Expr, offset: u64, n: u64) -> Option<Vec<String>> {
        match addr {
            Expr::I32Const(b) => Some(
                (0..n)
                    .map(|k| (u64::from(*b) + offset + k).to_string())
                    .collect(),
            ),
            Expr::Temp(_) | Expr::LocalGet(_) => {
                let base = self.masked(addr);
                Some(
                    (0..n)
                        .map(|k| match offset + k {
                            0 => base.clone(),
                            o => format!("{base} + {o}"),
                        })
                        .collect(),
                )
            }
            _ => None,
        }
    }

    /// The little-endian value of `n` bytes, read in place when the address allows it.
    /// A byte read past the end of the memory fails with E979, as the runtime's reads do.
    fn load_bytes(&self, addr: &Expr, offset: u64, n: u64, unit: &str) -> String {
        match self.byte_addresses(addr, offset, n) {
            Some(addrs) => {
                let terms: Vec<String> = addrs
                    .iter()
                    .enumerate()
                    .map(|(k, a)| match k {
                        0 => format!("mem[{a}]"),
                        k => format!("(mem[{a}] << {})", 8 * k),
                    })
                    .collect();
                format!("({})", terms.join(" + "))
            }
            None => format!("{}(mem, {})", self.rt(unit), self.address(addr, offset)),
        }
    }

    fn load(&self, op: LoadOp, addr: &Expr, offset: u64) -> String {
        use LoadOp::*;
        let a = self.address(addr, offset);
        let byte = format!("mem[{a}]");
        match op {
            I32Load8U | I64Load8U => byte,
            I32Load | I64Load32U => self.load_bytes(addr, offset, 4, "LoadI32"),
            I64Load => self.load_bytes(addr, offset, 8, "LoadI64"),
            F32Load => format!("{}(mem, {a})", self.rt("LoadF32")),
            F64Load => format!("{}(mem, {a})", self.rt("LoadF64")),
            I32Load16U | I64Load16U => self.load_bytes(addr, offset, 2, "Load16"),
            I32Load8S => format!("{}({byte})", self.rt("I32Extend8S")),
            I64Load8S => format!("{}({byte})", self.rt("I64Extend8S")),
            I32Load16S => format!(
                "{}({})",
                self.rt("I32Extend16S"),
                self.load_bytes(addr, offset, 2, "Load16")
            ),
            I64Load16S => format!(
                "{}({})",
                self.rt("I64Extend16S"),
                self.load_bytes(addr, offset, 2, "Load16")
            ),
            I64Load32S => format!(
                "{}({})",
                self.rt("I64Extend32S"),
                self.load_bytes(addr, offset, 4, "LoadI32")
            ),
        }
    }

    /// A store.
    /// An integer store writes its bytes in place.
    /// A write at the end of a blob appends to it, so the index of the first write is checked.
    /// It is the address of the first byte only if the last byte is inside the memory.
    /// So nothing is written when any byte is outside, as wasm requires.
    /// The bytes are the value's low bytes, so the value needs no mask.
    fn store(&self, w: &mut VimWriter, op: StoreOp, addr: &Expr, value: &Expr, offset: u64) {
        use StoreOp::*;
        let n = match op {
            I32Store8 | I64Store8 => 1,
            I32Store16 | I64Store16 => 2,
            I32Store | I64Store32 => 4,
            I64Store => 8,
            F32Store | F64Store => {
                let unit = if op == F32Store {
                    "StoreF32"
                } else {
                    "StoreF64"
                };
                let a = self.address(addr, offset);
                w.line(format!(
                    "{}(mem, {a}, {})",
                    self.rt(unit),
                    self.masked(value)
                ));
                return;
            }
        };
        let addrs = match self.byte_addresses(addr, offset, n) {
            Some(addrs) => addrs,
            None => {
                self.ea_var.set(true);
                w.line(format!("ea = {}", self.address(addr, offset)));
                (0..n)
                    .map(|k| match k {
                        0 => "ea".to_string(),
                        k => format!("ea + {k}"),
                    })
                    .collect()
            }
        };
        let byte: Box<dyn Fn(u64) -> String> = match int_const(value) {
            Some(c) => Box::new(move |k| ((c >> (8 * k)) & 255).to_string()),
            None => {
                let v = match value {
                    Expr::Temp(_) | Expr::LocalGet(_) => self.masked(value),
                    _ if n == 1 => self.expr(value, MaskContext::Modular),
                    _ => {
                        self.ev_var.set(true);
                        w.line(format!("ev = {}", self.expr(value, MaskContext::Modular)));
                        "ev".to_string()
                    }
                };
                Box::new(move |k| match k {
                    0 => format!("and({v}, 255)"),
                    k => format!("and({v} >> {}, 255)", 8 * k),
                })
            }
        };
        let last = &addrs[n as usize - 1];
        w.line(format!(
            "mem[{last} < len(mem) ? {} : {}()] = {}",
            addrs[0],
            self.rt("Oob"),
            byte(0)
        ));
        for k in 1..n {
            w.line(format!("mem[{}] = {}", addrs[k as usize], byte(k)));
        }
    }

    fn masked(&self, expr: &Expr) -> String {
        self.expr(expr, MaskContext::Masked)
    }

    fn expr(&self, expr: &Expr, ctx: MaskContext) -> String {
        match expr {
            Expr::I32Const(v) => v.to_string(),
            Expr::I64Const(v) => word(*v as i64),
            Expr::F32Const(bits) => {
                self.use_unit("rt/Trap");
                f32_literal(*bits)
            }
            Expr::F64Const(bits) => {
                self.use_unit("rt/Trap");
                f64_literal(*bits)
            }
            Expr::Temp(t) => temp(*t),
            Expr::LocalGet(idx) => format!("l{idx}"),
            Expr::GlobalGet(idx) => self.global(*idx),
            Expr::Un(UnOp::I32Eqz | UnOp::I64Eqz, a) if is_boolean(a) => {
                format!("({} ? 0 : 1)", self.cond(a))
            }
            Expr::Un(op, a) => {
                let a = self.expr(a, un_operand_context(*op));
                self.un(*op, &a, elide(ctx, expr))
            }
            Expr::Bin(op, a, b) => {
                if matches!(op, BinOp::I32And | BinOp::I64And) {
                    if let Some((e, c)) = fold_and_chain(a, b) {
                        return format!(
                            "and({}, {})",
                            self.expr(e, MaskContext::Reducing),
                            word(c as i64)
                        );
                    }
                }
                if let Some((ra, rb)) = self.eq_rewrite_operands(*op, a, b) {
                    return self.bin(*op, &ra, &rb, b, false);
                }
                let ra = self.expr(a, bin_operand_context(*op, 0, b, ctx));
                let rb = match shift_width(*op) {
                    Some(bits) => match self.shift_count(b, bits) {
                        Some(rb) => rb,
                        None => return unshifted(*op, ra, elide(ctx, expr)),
                    },
                    None => self.expr(b, bin_operand_context(*op, 1, a, ctx)),
                };
                self.bin(*op, &ra, &rb, b, elide(ctx, expr))
            }
            Expr::Load { op, addr, offset } => self.load(*op, addr, *offset),
            Expr::Select { cond, then, els } => format!(
                "({} ? {} : {})",
                self.cond(cond),
                self.masked(then),
                self.masked(els)
            ),
            Expr::MemorySize => "(len(mem) / 65536)".to_string(),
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
                format!("and({}, {})", self.expr(b, MaskContext::Modular), bits - 1)
            }
        })
    }

    /// An expression in boolean context: a Vim boolean, not the i32 0 or 1.
    fn cond(&self, e: &Expr) -> String {
        match e {
            Expr::Un(UnOp::I32Eqz | UnOp::I64Eqz, a) => self.not_cond(a),
            Expr::Bin(op, a, b) => match comparison(*op) {
                Some(rel) => {
                    let (ra, rb) = match self.eq_rewrite_operands(*op, a, b) {
                        Some(pair) => pair,
                        None => (self.masked(a), self.masked(b)),
                    };
                    rel_form(rel, &ra, &rb, b)
                }
                None => self.nonzero_test(e),
            },
            _ => self.nonzero_test(e),
        }
    }

    fn nonzero_test(&self, e: &Expr) -> String {
        match eq_const_rewrite(e, 0, ELISION_LIMIT) {
            Some((x, ctx, t)) => format!("{} != {}", self.expr(x, ctx), word_of(t)),
            None => format!("{} != 0", self.masked(e)),
        }
    }

    fn not_cond(&self, e: &Expr) -> String {
        match e {
            Expr::Un(UnOp::I32Eqz | UnOp::I64Eqz, a) => self.cond(a),
            Expr::Bin(op, ..) if comparison(*op).is_some() => format!("!({})", self.cond(e)),
            _ => match eq_const_rewrite(e, 0, ELISION_LIMIT) {
                Some((x, ctx, t)) => format!("{} == {}", self.expr(x, ctx), word_of(t)),
                None => format!("{} == 0", self.masked(e)),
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
        Some((self.expr(x, ctx), word_of(t)))
    }

    fn un(&self, op: UnOp, a: &str, elide_mask: bool) -> String {
        use UnOp::*;
        let call = |unit: &str| format!("{}({a})", self.rt(unit));
        let f32 = |inner: String| format!("{}({inner})", self.rt("F32"));
        match op {
            I32Eqz | I64Eqz => format!("({a} == 0 ? 1 : 0)"),
            I32Clz => call("I32Clz"),
            I32Ctz => call("I32Ctz"),
            I64Clz => call("I64Clz"),
            I64Ctz => call("I64Ctz"),
            I32Popcnt | I64Popcnt => call("Popcnt"),
            F32Abs | F64Abs => format!("abs({a})"),
            F32Neg | F64Neg => format!("(-{})", paren_neg(a)),
            F32Ceil | F64Ceil => format!("ceil({a})"),
            F32Floor | F64Floor => format!("floor({a})"),
            F32Trunc | F64Trunc => format!("trunc({a})"),
            F32Nearest | F64Nearest => call("Nearest"),
            F32Sqrt => f32(format!("sqrt({a})")),
            F64Sqrt => format!("sqrt({a})"),
            I32WrapI64 => mask32_unless(elide_mask, a.to_string()),
            I32TruncF32S | I32TruncF64S => call("TruncS32"),
            I32TruncF32U | I32TruncF64U => call("TruncU32"),
            I64TruncF32S | I64TruncF64S => call("TruncS64"),
            I64TruncF32U | I64TruncF64U => call("TruncU64"),
            I32TruncSatF32S | I32TruncSatF64S => call("SatS32"),
            I32TruncSatF32U | I32TruncSatF64U => call("SatU32"),
            I64TruncSatF32S | I64TruncSatF64S => call("SatS64"),
            I64TruncSatF32U | I64TruncSatF64U => call("SatU64"),
            I64ExtendI32S => call("S32"),
            I64ExtendI32U => a.to_string(),
            F32ConvertI32S => f32(format!("({}({a}) + 0.0)", self.rt("S32"))),
            F32ConvertI32U => f32(format!("({a} + 0.0)")),
            F32ConvertI64S => call("CvtF32S"),
            F32ConvertI64U => call("CvtF32U"),
            F64ConvertI32S => format!("({}({a}) + 0.0)", self.rt("S32")),
            F64ConvertI32U | F64ConvertI64S => format!("({a} + 0.0)"),
            F64ConvertI64U => call("CvtF64U"),
            F32DemoteF64 => call("F32"),
            // A double holding an f32 value is that value as an f64.
            F64PromoteF32 => a.to_string(),
            I32ReinterpretF32 => call("F32Bits"),
            I64ReinterpretF64 => call("F64Bits"),
            F32ReinterpretI32 => call("F32FromBits"),
            F64ReinterpretI64 => call("F64FromBits"),
            I32Extend8S => call("I32Extend8S"),
            I32Extend16S => call("I32Extend16S"),
            I64Extend8S => call("I64Extend8S"),
            I64Extend16S => call("I64Extend16S"),
            I64Extend32S => call("I64Extend32S"),
        }
    }

    /// A binary operation of the rendered operands `a` and `b`; `rhs` is `b` before rendering.
    fn bin(&self, op: BinOp, a: &str, b: &str, rhs: &Expr, elide_mask: bool) -> String {
        use BinOp::*;
        if let Some(rel) = comparison(op) {
            return format!("({} ? 1 : 0)", rel_form(rel, a, b, rhs));
        }
        let call = |unit: &str| format!("{}({a}, {b})", self.rt(unit));
        let f32 = |inner: String| format!("{}({inner})", self.rt("F32"));
        // A divisor known to be neither 0 nor -1 needs neither check.
        let plain_divisor = int_const(rhs).is_some_and(|c| c != 0 && c != -1);
        match op {
            I32Add => mask32_unless(elide_mask, format!("({a} + {b})")),
            I32Sub => mask32_unless(elide_mask, format!("({a} - {b})")),
            I32Mul => mask32_unless(elide_mask, format!("({a} * {b})")),
            I64Add => format!("({a} + {b})"),
            I64Sub => format!("({a} - {b})"),
            I64Mul => format!("({a} * {b})"),
            I32DivS => call("I32DivS"),
            I32RemS => call("I32RemS"),
            // The operands of an i32 are non-negative, so `/` and `%` are the unsigned ones.
            I32DivU if plain_divisor => format!("({a} / {b})"),
            I32RemU if plain_divisor => format!("({a} % {b})"),
            I32DivU => call("I32DivU"),
            I32RemU => call("I32RemU"),
            I64DivS if plain_divisor => format!("({a} / {b})"),
            I64RemS if plain_divisor => format!("({a} % {b})"),
            I64DivS => call("I64DivS"),
            I64DivU => call("I64DivU"),
            I64RemS => call("I64RemS"),
            I64RemU => call("I64RemU"),
            I32And | I64And => format!("and({a}, {b})"),
            I32Or | I64Or => format!("or({a}, {b})"),
            I32Xor | I64Xor => format!("xor({a}, {b})"),
            I32Shl => mask32_unless(elide_mask, format!("({a} << {b})")),
            I64Shl => format!("({a} << {b})"),
            // `>>` is a logical shift.
            I32ShrU | I64ShrU => format!("({a} >> {b})"),
            I32ShrS => call("I32ShrS"),
            I64ShrS => call("I64ShrS"),
            I32Rotl => call("I32Rotl"),
            I32Rotr => call("I32Rotr"),
            I64Rotl => call("I64Rotl"),
            I64Rotr => call("I64Rotr"),
            F32Add => f32(format!("{a} + {b}")),
            F32Sub => f32(format!("{a} - {b}")),
            F32Mul => f32(format!("{a} * {b}")),
            F32Div => f32(format!("{a} / {b}")),
            F64Add => format!("({a} + {b})"),
            F64Sub => format!("({a} - {b})"),
            F64Mul => format!("({a} * {b})"),
            F64Div => format!("({a} / {b})"),
            F32Min | F64Min => call("Fmin"),
            F32Max | F64Max => call("Fmax"),
            F32Copysign | F64Copysign => call("Copysign"),
            _ => unreachable!("op {op:?} is a comparison, rendered by `rel_form`"),
        }
    }
}

/// The operand of a unary minus: a negative literal is in parentheses already.
fn paren_neg(a: &str) -> String {
    if a.starts_with('-') {
        format!("({a})")
    } else {
        a.to_string()
    }
}

/// A comparison as a Vim boolean.
/// A signed i32 view XORs the sign bit, which maps the signed order onto the unsigned one.
/// An unsigned i64 view does the same to signed words; a constant side is folded.
fn rel_form((r, view): (&str, CompareOperands), a: &str, b: &str, rhs: &Expr) -> String {
    let flip = |x: &str, bit: i64, constant: Option<i64>| match constant {
        Some(c) => word(c ^ bit),
        None => format!("xor({x}, {})", word(bit)),
    };
    match view {
        CompareOperands::Signed32 => format!(
            "{} {r} {}",
            flip(a, 1 << 31, None),
            flip(b, 1 << 31, int_const(rhs))
        ),
        CompareOperands::Unsigned64 => format!(
            "{} {r} {}",
            flip(a, i64::MIN, None),
            flip(b, i64::MIN, int_const(rhs))
        ),
        _ => format!("{a} {r} {b}"),
    }
}

/// The thresholds of [`licm`].
/// Vim runs each hoisted load as an index and three shifts, and each guard as two compares.
/// So one hoisted load is already worth the guards.
const LICM_PARAMS: licm::Params = licm::Params {
    min_hoisted_with_stores: 1,
};

/// The functions as emitted: byte-scatter loops fused, then invariant loads hoisted.
/// Loop bodies are not extracted, since a call costs Vim more than a loop iteration does.
fn transformed_funcs(module: &Module) -> Vec<Func> {
    let mut funcs = module.funcs.clone();
    fuse::fuse_byte_scatter(&mut funcs);
    licm::hoist(
        &mut funcs,
        &module.types,
        licm::memory_min_bytes(module),
        &LICM_PARAMS,
    );
    funcs
}

/// Whether `stmt` emits any line.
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

/// The bytes of one line of a data segment; a blob literal is two hexadecimal digits a byte.
const DATA_CHUNK: usize = 4096;

fn blob_literal(data: &[u8]) -> String {
    let mut out = String::with_capacity(2 + 2 * data.len());
    out.push_str("0z");
    for b in data {
        out.push_str(&format!("{b:02X}"));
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
        assert!(bundle.contains("def Rt_Trap("));
    }

    /// The runtime name a unit references, mapped to the unit defining it.
    /// `Rt_Wasi_<name>` is `wasi/<name>`; any other `Rt_<Name>` is `rt/<Name>`.
    fn unit_of(name: &str) -> Option<String> {
        let id = match name.strip_prefix("Wasi_") {
            Some(rest) => format!("wasi/{rest}"),
            None => format!("rt/{name}"),
        };
        bundler().has_unit(&id).then_some(id)
    }

    #[test]
    fn declared_requires_cover_references() {
        let re = regex::Regex::new(r"Rt_((?:Wasi_)?[A-Za-z0-9_]+)\(").unwrap();
        for unit in bundler().units() {
            let declared: BTreeSet<&str> = unit.requires.iter().map(String::as_str).collect();
            for cap in re.captures_iter(&unit.body) {
                let Some(id) = unit_of(&cap[1]) else { continue };
                if id == unit.id {
                    continue;
                }
                assert!(
                    declared.contains(id.as_str()),
                    "unit {} references {id} without `# requires: {id}`",
                    unit.id
                );
            }
        }
    }

    #[test]
    fn float_literals_read_back_in_vim_syntax() {
        assert_eq!(f64_literal(1.0f64.to_bits()), "1.0");
        assert_eq!(f64_literal(1e300f64.to_bits()), "1.0e300");
        assert_eq!(f64_literal(5e-324f64.to_bits()), "5.0e-324");
        assert_eq!(f64_literal((-0.0f64).to_bits()), "(-0.0)");
        assert_eq!(f64_literal(f64::INFINITY.to_bits()), "Rt_INF");
    }
}
