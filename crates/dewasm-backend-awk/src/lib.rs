//! awk backend: translates dewasm IR into a POSIX awk program with its runtime inside.
//!
//! Lowering conventions:
//! - Every awk value is a double.
//!   An i32 is masked-unsigned in one, and an i64 is two of them: the low and the high word.
//!   A variable `x` of an i64 has its high word in `xh`.
//!   A function returns the low word of its first result and leaves the high word in `DEWASM_H`.
//!   It leaves any further result `k` in `DEWASM_R<k>` and `DEWASM_R<k>h`.
//! - f32/f64 are doubles; an f32 result is re-rounded by `Rt_F32`.
//!   No awk reads the payload or the sign of a NaN, so every NaN is the positive quiet one.
//! - awk has one namespace, so every name of an artifact starts with its module name.
//!   An internal name is `NAME__X`, and a name of the host interface is `NAME_x`.
//!   The units say `Rt_` and `Api_` for those two prefixes.
//! - Memory is the array `NAME__M` of 32-bit words; a word never written reads as 0.
//! - awk has no exceptions, and mawk refuses `next` and `exit` in a function as a way out.
//!   A trap sets `DEWASM_TRAP`, and each function returns when it reads it set.
//!   A function reads it before an effect a trap must prevent, and before a loop repeats.
//! - awk has no labels, and `break` and `continue` reach the innermost `while` only.
//!   A referenced loop is `while (1)`.
//!   A branch to the innermost loop is `continue`, and one to a label that ends with it is `break`.
//!   Any other branch sets the per-function register `br` to its label.
//!   Statements after a possible branch run under `if (br == 0)`.
//! - Byte-scatter loops are fused, and invariant loads hoisted, by the shared passes.
//!
//! The runtime is composed from per-function units under `units/`, named with the prefix `Rt_`.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::OnceLock;

use anyhow::Result;
use dewasm_backend::masking::{fold_and_chain, Elision, IntModel, MaskContext, ShiftCountMode};
use dewasm_backend::{
    check_module_support, comparison, fuse, is_boolean, is_wasi_module, licm, module_name_error,
    type_key, wasi_bundled, Backend, CompareOperands, GenOptions, Mode, OutputFile, RuntimeBundler,
    RuntimeLinkage, RuntimeScope, SupportStatus,
};
use dewasm_core::feature::Feature;
use dewasm_core::ir::{
    BinOp, BrTarget, ElemItem, ElemKind, ExportKind, Expr, Func, LoadOp, Module, Stmt, StoreOp,
    Temp, UnOp, ValType,
};

include!(concat!(env!("OUT_DIR"), "/units.rs"));

/// The runtime unit bundler for awk (see `crates/dewasm-backend-awk/units/`).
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

/// The runtime for the closure of `seeds`, with its names under the module name `name`.
pub fn runtime(seeds: &BTreeSet<String>, name: &str) -> Result<String> {
    Ok(prefixed(&bundler().bundle(seeds, 0)?, name))
}

/// `source` with each name that starts with `Rt_` or `Api_` moved under the module name `name`.
fn prefixed(source: &str, name: &str) -> String {
    let internal = format!("{name}__");
    let api = format!("{name}_");
    let bytes = source.as_bytes();
    let mut out = String::with_capacity(source.len() + source.len() / 8);
    let mut i = 0;
    while i < source.len() {
        let starts_name = i == 0 || !is_name_byte(bytes[i - 1]);
        if starts_name && source[i..].starts_with("Rt_") {
            out.push_str(&internal);
            i += 3;
        } else if starts_name && source[i..].starts_with("Api_") {
            out.push_str(&api);
            i += 4;
        } else {
            let c = source[i..].chars().next().expect("in bounds");
            out.push(c);
            i += c.len_utf8();
        }
    }
    out
}

/// The most names a call may hold: the arguments it passes and the names its function declares.
///
/// The One True Awk stops a call over 50 of them.
/// mawk pushes a call's locals on a stack of 1024 cells before it checks for room.
/// It keeps 271 cells free for that, so a function of a few thousand locals writes past it.
const CALL_NAMES: usize = 50;

/// Move the least used of `vars` beyond the call's room into the local array `sv`.
/// A call passes every parameter, so each one counts twice.
fn spill(body: String, params: usize, vars: Vec<String>) -> (String, Vec<String>) {
    if 2 * params + vars.len() <= CALL_NAMES {
        return (body, vars);
    }
    let room = CALL_NAMES.saturating_sub(2 * params + 1).min(vars.len());
    let names = name_spans(&body);
    let mut uses: HashMap<&str, usize> = vars.iter().map(|v| (v.as_str(), 0)).collect();
    for &(start, end) in &names {
        if let Some(n) = uses.get_mut(&body[start..end]) {
            *n += 1;
        }
    }
    let mut order: Vec<&String> = vars.iter().collect();
    order.sort_by_key(|v| std::cmp::Reverse(uses[v.as_str()]));
    let slots: HashMap<&str, usize> = order[room..]
        .iter()
        .enumerate()
        .map(|(k, v)| (v.as_str(), k))
        .collect();
    let mut out = String::with_capacity(body.len() + body.len() / 4);
    let mut from = 0;
    for &(start, end) in &names {
        if let Some(k) = slots.get(&body[start..end]) {
            out.push_str(&body[from..start]);
            out.push_str(&format!("sv[{k}]"));
            from = end;
        }
    }
    out.push_str(&body[from..]);
    let mut kept: Vec<String> = order[..room].iter().map(|v| (*v).clone()).collect();
    kept.sort();
    kept.push("sv".to_string());
    (out, kept)
}

/// The byte spans of the whole names of awk `source` outside its string literals.
fn name_spans(source: &str) -> Vec<(usize, usize)> {
    let bytes = source.as_bytes();
    let mut spans = Vec::new();
    let mut i = 0;
    let mut in_string = false;
    while i < bytes.len() {
        let b = bytes[i];
        if in_string {
            if b == b'\\' {
                i += 1;
            } else if b == b'"' {
                in_string = false;
            }
            i += 1;
        } else if b == b'"' {
            in_string = true;
            i += 1;
        } else if is_name_byte(b) {
            let start = i;
            while i < bytes.len() && is_name_byte(bytes[i]) {
                i += 1;
            }
            spans.push((start, i));
        } else {
            i += 1;
        }
    }
    spans
}

fn is_name_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// The internal name of a standalone program; `--module-name` only names its file.
pub const STANDALONE_NAME: &str = "main";

/// Locate an awk to run generated programs: `$DEWASM_AWK`, then `mawk`.
/// A missing interpreter is a loud failure at the call site, not here.
pub fn find_awk() -> Option<std::path::PathBuf> {
    static AWK: OnceLock<Option<std::path::PathBuf>> = OnceLock::new();
    AWK.get_or_init(|| {
        let mut candidates = Vec::new();
        if let Ok(env) = std::env::var("DEWASM_AWK") {
            candidates.push(env);
        }
        candidates.push("mawk".to_string());
        candidates.into_iter().find_map(|c| runs_awk(&c))
    })
    .clone()
}

/// `name` as a path, when it names an awk that runs a POSIX program.
pub fn runs_awk(name: &str) -> Option<std::path::PathBuf> {
    let out = std::process::Command::new(name)
        .args(["BEGIN { print 1 + 1 }"])
        .stdin(std::process::Stdio::null())
        .output()
        .ok()?;
    (String::from_utf8_lossy(&out.stdout).trim() == "2").then(|| std::path::PathBuf::from(name))
}

/// The depth of guest calls past which a call traps with "call stack exhausted".
/// It counts only the functions that can recurse, since only those can reach it.
const DEPTH_LIMIT: u32 = 20000;

pub struct AwkBackend;

impl Backend for AwkBackend {
    fn name(&self) -> &str {
        "awk"
    }

    fn file_extension(&self) -> &str {
        "awk"
    }

    fn has_wasi_p1(&self, name: &str) -> bool {
        name.starts_with(|c: char| c.is_ascii_lowercase())
            && bundler().has_unit(&format!("wasi/{name}"))
    }

    fn feature_status(&self, feature: Feature) -> SupportStatus {
        match feature {
            // awk numbers are IEEE doubles; f32 re-rounds through `Rt_F32`.
            Feature::Floats => SupportStatus::Supported,
            // A table is an array of its own, and the bulk operations are runtime units.
            Feature::MultipleTables | Feature::TableBulkOps => SupportStatus::Supported,
            // awk cannot make one global array or variable a name of another.
            // So a memory, a table, or a global is never shared between two artifacts.
            _ => SupportStatus::Unsupported,
        }
    }

    fn generate(&self, module: &Module, opts: &GenOptions) -> Result<Vec<OutputFile>> {
        if opts.mode == Mode::Library {
            check_module_name(&opts.module_name)?;
        }
        if let RuntimeLinkage::Alias(_) = opts.runtime {
            anyhow::bail!(
                "the awk backend embeds its runtime in each program; it has no shared one"
            );
        }
        let (name, mode) = match opts.mode {
            Mode::Library => (opts.module_name.as_str(), Mode::Library),
            Mode::Standalone => (STANDALONE_NAME, Mode::Standalone),
        };
        let wasi = wasi_bundled(module, opts.default_wasi, bundler());
        let mut out = generate_inner(module, name, mode, opts.default_wasi, opts.function_names)?;
        if opts.mode == Mode::Standalone {
            out.push('\n');
            out.push_str(&standalone_main(wasi));
        }
        Ok(vec![OutputFile {
            name: format!("{}.awk", opts.module_name),
            contents: out.into_bytes(),
        }])
    }
}

/// The program around a standalone module, run as `awk -f FILE -- ARGS...`.
/// A leading run of `--dir` and `--env` flags sets up WASI; the rest is the guest's `argv[1..]`.
/// No directory can be preopened, so `--dir` flags are read and dropped.
/// An `--env` name given twice keeps its first position and its last value, as Wasmtime does.
/// It exits with the guest's `proc_exit` code, 134 on a trap, and 0 otherwise.
/// awk does not pass the name of its program file, so the guest's `argv[0]` is the fixed `main`.
fn standalone_main(wasi: bool) -> String {
    let set_wasi = if wasi {
        format!(
            "  main_argv[0] = \"{STANDALONE_NAME}\"\n  main_argc = 1\n  \
             for (; i < ARGC; i++) main_argv[main_argc++] = ARGV[i]\n  \
             for (k = 0; k < nkeys; k++) main_envv[k] = env[keys[k]]\n  main_envc = nkeys\n"
        )
    } else {
        String::new()
    };
    format!(
        r#"function main__Usage(flag) {{
  printf "%s requires a %s argument\n", flag, (flag == "--env" ? "NAME[=VAL]" : "HOST::GUEST") > "/dev/stderr"
  exit 1
}}

BEGIN {{
  nkeys = 0
  for (i = 1; i < ARGC; i++) {{
    arg = ARGV[i]
    if (arg == "--") {{
      i++
      break
    }}
    if (arg == "--dir" || substr(arg, 1, 6) == "--dir=") flag = "--dir"
    else if (arg == "--env" || substr(arg, 1, 6) == "--env=") flag = "--env"
    else break
    if (arg == flag) {{
      if (i + 1 >= ARGC) main__Usage(flag)
      spec = ARGV[++i]
    }} else {{
      spec = substr(arg, 7)
    }}
    if (flag != "--env") continue
    key = spec
    sub(/=.*/, "", key)
    if (index(spec, "=")) entry = spec
    else if (key in ENVIRON) entry = key "=" ENVIRON[key]
    else continue
    if (!(key in env)) keys[nkeys++] = key
    env[key] = entry
  }}
{set_wasi}  if (main_instantiate(imports)) main_invoke("_start", args)
  if (DEWASM_TRAP == 2) exit DEWASM_EXIT
  if (DEWASM_TRAP == 3) {{
    printf "link error: %s\n", DEWASM_MSG > "/dev/stderr"
    exit 1
  }}
  if (DEWASM_TRAP) {{
    printf "trap: %s\n", DEWASM_MSG > "/dev/stderr"
    exit 134
  }}
  exit 0
}}
"#
    )
}

/// The library-mode module name is the prefix of every name, used unchanged.
/// So it is an identifier, and an identifier awk would read as one name with what follows it.
fn check_module_name(name: &str) -> Result<()> {
    let ok = name.starts_with(|c: char| c.is_ascii_alphabetic())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    if ok {
        Ok(())
    } else {
        Err(module_name_error(
            "awk",
            name,
            "an identifier: [A-Za-z] then [A-Za-z0-9_] (e.g. add, sqlite3_shell)",
        ))
    }
}

/// The first line of the function `name`.
/// awk has no local variables, so they follow the parameters, set apart by two spaces.
fn header(name: &str, params: &[String], locals: &[String]) -> String {
    let sep = match (params.is_empty(), locals.is_empty()) {
        (_, true) => "",
        (true, false) => " ",
        (false, false) => ",  ",
    };
    format!(
        "function {name}({}{sep}{}) {{",
        params.join(", "),
        locals.join(", ")
    )
}

/// A value from or for the host goes through `* 1`, which makes a number of it.
/// `+ 0` would too, but it turns -0 into +0.
///
/// An awk string literal of `bytes`.
/// A byte outside printable ASCII is an octal escape.
/// So no character encoding of the environment reads it as part of a character.
pub fn awk_string(bytes: &[u8]) -> String {
    let mut out = String::from("\"");
    for &b in bytes {
        match b {
            b'"' => out.push_str("\\\""),
            b'\\' => out.push_str("\\\\"),
            b'/' => out.push('/'),
            0x20..=0x7e => out.push(b as char),
            _ => out.push_str(&format!("\\{b:03o}")),
        }
    }
    out.push('"');
    out
}

/// Whether a library of `module` calls the host's `NAME_import`.
/// It does when it imports a function, unless the bundled WASI is its only provider.
pub fn needs_import_hook(module: &Module) -> bool {
    !module.imported_funcs.is_empty()
}

/// The module as awk source: its runtime, its functions, and its interface.
/// `name` is the prefix of every name the source defines.
pub fn generate_inner(
    module: &Module,
    name: &str,
    mode: Mode,
    default_wasi: bool,
    function_names: bool,
) -> Result<String> {
    check_module_support(&AwkBackend, module)?;
    let funcs = transformed_funcs(module);
    let (may_trap, deep) = call_analysis(module, &funcs);
    let gen = Gen {
        module,
        funcs: &funcs,
        p: format!("{name}__"),
        api: format!("{name}_"),
        mode,
        default_wasi,
        function_names,
        el: Elision::none_in(IntModel::Perl, ELISION_LIMIT),
        may_trap,
        deep,
        uses: RefCell::new(BTreeSet::new()),
        tables: RefCell::new(Vec::new()),
        dispatchers: RefCell::new(BTreeMap::new()),
        f: FnState::default(),
    };
    let body = gen.module_body();
    let uses = gen.uses.into_inner();
    let mut out = String::from("# Generated by dewasm. Do not edit.\n\n");
    out.push_str(&runtime(&uses, name)?);
    out.push('\n');
    out.push_str(&body);
    Ok(out)
}

/// A writer of lines, each starting with the spaces of its depth.
struct AwkWriter {
    buf: String,
    indent: usize,
}

impl AwkWriter {
    fn new(indent: usize) -> Self {
        AwkWriter {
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

    fn close(&mut self, s: impl AsRef<str>) {
        self.indent -= 1;
        self.line(s);
    }

    /// A line between two blocks of one statement, such as `} else {`.
    fn middle(&mut self, s: impl AsRef<str>) {
        self.indent -= 1;
        self.line(s);
        self.indent += 1;
    }

    fn finish(self) -> String {
        self.buf
    }
}

/// 2^32: an i32 is a value modulo 2^32.
const M32: i128 = 1 << 32;
const M32S: &str = "4294967296";

/// A double holds every integer up to 2^53 exactly.
/// An exposed i32 intermediate under this bound stays exact.
const ELISION_LIMIT: i128 = 1 << 53;

/// An rendered i32 expression and the bounds of the value it yields.
/// The value is congruent to the wasm value modulo 2^32.
#[derive(Clone)]
struct Rend {
    s: String,
    lo: i128,
    hi: i128,
}

impl Rend {
    fn new(s: String, lo: i128, hi: i128) -> Rend {
        Rend { s, lo, hi }
    }

    fn full(s: String) -> Rend {
        Rend::new(s, 0, M32 - 1)
    }

    fn bool(s: String) -> Rend {
        Rend::new(s, 0, 1)
    }
}

/// The masked form of `r`: its value reduced into `[0, 2^32)`.
/// awk's `%` takes the sign of its dividend, so a negative value is moved up first.
fn mask(r: Rend) -> Rend {
    let s = if r.lo >= 0 && r.hi < M32 {
        return r;
    } else if r.lo >= 0 {
        format!("({} % {M32S})", r.s)
    } else if r.lo >= -M32 {
        format!("(({} + {M32S}) % {M32S})", r.s)
    } else {
        format!("(({} % {M32S} + {M32S}) % {M32S})", r.s)
    };
    let hi = if r.lo >= 0 {
        r.hi.min(M32 - 1)
    } else {
        M32 - 1
    };
    Rend::new(s, 0, hi)
}

/// An integer as an awk literal; a negative one is in parentheses.
fn int_lit(v: i128) -> String {
    if v < 0 {
        format!("({v})")
    } else {
        v.to_string()
    }
}

/// 2^k as an awk literal.
fn pow2(k: u32) -> String {
    (1u128 << k).to_string()
}

/// Whether `s` is a variable or a number, which costs nothing to read twice.
fn is_atom(s: &str) -> bool {
    let s = s
        .strip_prefix('(')
        .and_then(|s| s.strip_suffix(')'))
        .unwrap_or(s);
    let s = s.strip_prefix('-').unwrap_or(s);
    !s.is_empty()
        && (s.parse::<f64>().is_ok()
            || (s.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                && s.bytes().all(is_name_byte)))
}

/// Whether the awk expression `s` reads the variable `var`.
fn mentions(s: &str, var: &str) -> bool {
    let bytes = s.as_bytes();
    let mut from = 0;
    while let Some(k) = s[from..].find(var) {
        let at = from + k;
        let end = at + var.len();
        let before = at == 0 || !is_name_byte(bytes[at - 1]);
        let after = end == s.len() || !is_name_byte(bytes[end]);
        if before && after {
            return true;
        }
        from = at + 1;
    }
    false
}

/// The value type of a wasm value type's variable class, for naming temps.
fn temp(t: Temp) -> String {
    let kind = match t.ty {
        ValType::I32 => "i",
        ValType::I64 => "j",
        ValType::F32 => "x",
        ValType::F64 => "y",
        _ => "r",
    };
    format!("{kind}{}", t.depth)
}

/// The type of the value `op` yields.
fn un_type(op: UnOp) -> ValType {
    use UnOp::*;
    match op {
        I32Eqz | I64Eqz => ValType::I32,
        _ => prefix_type(&format!("{op:?}")),
    }
}

fn bin_type(op: BinOp) -> ValType {
    if comparison(op).is_some() {
        ValType::I32
    } else {
        prefix_type(&format!("{op:?}"))
    }
}

/// The type a wasm operator's name starts with, which is the type of its result.
fn prefix_type(name: &str) -> ValType {
    match &name[..3] {
        "I32" => ValType::I32,
        "I64" => ValType::I64,
        "F32" => ValType::F32,
        _ => ValType::F64,
    }
}

fn load_type(op: LoadOp) -> ValType {
    prefix_type(&format!("{op:?}"))
}

/// The memory address of an access: an atom and a static offset.
struct Addr {
    base: String,
    offset: u64,
}

impl Addr {
    /// The address of byte `k` of the access.
    fn at(&self, k: u64) -> String {
        let off = self.offset + k;
        if let Ok(b) = self.base.parse::<u64>() {
            return (b + off).to_string();
        }
        match off {
            0 => self.base.clone(),
            o => format!("({} + {o})", self.base),
        }
    }

    /// The bound expression `ADDR + k`, for a comparison with the memory size.
    fn last(&self, k: u64) -> String {
        let off = self.offset + k;
        if let Ok(b) = self.base.parse::<u64>() {
            return (b + off).to_string();
        }
        match off {
            0 => self.base.clone(),
            o => format!("{} + {o}", self.base),
        }
    }
}

/// The state of the function being rendered.
#[derive(Default)]
struct FnState {
    /// The local variables the body names, beyond the parameters.
    vars: RefCell<BTreeSet<String>>,
    /// The types of the parameters and the locals, by local index.
    locals: RefCell<Vec<ValType>>,
    results: RefCell<Vec<ValType>>,
    /// Lines to emit before the statement being rendered: its operands, evaluated in order.
    pre: RefCell<Vec<String>>,
    /// The scratch variables `u<k>` the statement being rendered has taken.
    scratch: Cell<u32>,
    /// Whether the function counts its depth in `DEWASM_DEPTH`.
    counted: Cell<bool>,
    /// The innermost `while` around the statement being rendered.
    /// It is the loop's label and the labels whose end is where the `while` ends.
    innermost: RefCell<Option<(u32, Vec<u32>)>>,
    /// The labels a branch of the function being rendered sets `br` to.
    br_labels: RefCell<BTreeSet<u32>>,
    /// The labels the leaf statement being rendered sets `br` to.
    leaf_labels: RefCell<BTreeSet<u32>>,
    /// The loop labels, whose branches go back.
    loops: RefCell<BTreeSet<u32>>,
}

struct Gen<'a> {
    module: &'a Module,
    funcs: &'a [Func],
    /// The prefix of every internal name: `NAME__`.
    p: String,
    /// The prefix of every name of the host interface: `NAME_`.
    api: String,
    mode: Mode,
    default_wasi: bool,
    function_names: bool,
    el: Elision,
    /// Whether a call of each function can return with a trap pending, by function index.
    may_trap: Vec<bool>,
    /// Whether each function can recurse, so it counts its depth, by function index.
    deep: Vec<bool>,
    uses: RefCell<BTreeSet<String>>,
    /// The label lists of the `br_table`s, arrays `NAME__BT0`, `NAME__BT1`, ...
    tables: RefCell<Vec<String>>,
    /// The `call_indirect` dispatchers by type key, with their index.
    dispatchers: RefCell<BTreeMap<String, (usize, u32)>>,
    f: FnState,
}

impl<'a> Gen<'a> {
    fn use_unit(&self, id: &str) {
        self.uses.borrow_mut().insert(id.to_string());
    }

    /// Reference the runtime name of unit `rt/<name>`.
    fn rt(&self, name: &str) -> String {
        self.use_unit(&format!("rt/{name}"));
        format!("{}{name}", self.p)
    }

    /// A runtime variable that `rt/_prelude` sets, such as `P`.
    fn rv(&self, name: &str) -> String {
        format!("{}{name}", self.p)
    }

    fn func_name(&self, func_idx: u32) -> String {
        if (func_idx as usize) < self.module.imported_funcs.len() {
            return format!("{}Imp{func_idx}", self.p);
        }
        let suffix =
            dewasm_backend::function_name_suffix(self.module, func_idx, self.function_names);
        format!("{}f{func_idx}{suffix}", self.p)
    }

    fn global(&self, idx: u32) -> String {
        format!("{}G{idx}", self.p)
    }

    fn global_type(&self, idx: u32) -> ValType {
        self.module.global_type(idx)
    }

    fn mem(&self) -> String {
        self.rv("M")
    }

    fn mem_size(&self) -> String {
        self.rv("MS")
    }

    fn var(&self, name: String) -> String {
        self.f.vars.borrow_mut().insert(name.clone());
        name
    }

    fn local(&self, idx: u32) -> String {
        self.var(format!("l{idx}"))
    }

    fn temp(&self, t: Temp) -> String {
        self.var(temp(t))
    }

    /// The high-word variable of an i64 variable.
    fn hi_of(&self, v: &str) -> String {
        if v.starts_with(&self.p) || v.starts_with("DEWASM_") {
            format!("{v}h")
        } else {
            self.var(format!("{v}h"))
        }
    }

    /// A fresh scratch variable for the statement being rendered.
    fn scratch(&self) -> String {
        let k = self.f.scratch.get();
        self.f.scratch.set(k + 1);
        self.var(format!("u{k}"))
    }

    fn pre(&self, line: String) {
        self.f.pre.borrow_mut().push(line);
    }

    /// `s` as an atom: itself, or a scratch variable it is first stored in.
    fn atom(&self, s: String) -> String {
        if is_atom(&s) {
            s
        } else {
            let u = self.scratch();
            self.pre(format!("{u} = {s}"));
            u
        }
    }

    /// Emit the lines the rendered statement needs first.
    fn flush_pre(&self, w: &mut AwkWriter) {
        for line in self.f.pre.take() {
            w.line(line);
        }
        self.f.scratch.set(0);
    }

    /// A recursive function reads `DEWASM_TRAP` right after a call that may trap.
    /// The depth limit traps under thousands of frames of it.
    /// Each frame would run the rest of its body up to its next check.
    fn unwind_check(&self, w: &mut AwkWriter, pending: &mut bool) {
        if *pending && self.f.counted.get() {
            w.line(self.trap_check());
            *pending = false;
        }
    }

    fn trap_check(&self) -> &'static str {
        "if (DEWASM_TRAP) return"
    }

    fn expr_type(&self, e: &Expr) -> ValType {
        match e {
            Expr::I32Const(_) | Expr::MemorySize => ValType::I32,
            Expr::I64Const(_) => ValType::I64,
            Expr::F32Const(_) => ValType::F32,
            Expr::F64Const(_) => ValType::F64,
            Expr::Temp(t) => t.ty,
            Expr::LocalGet(i) => self.f.locals.borrow()[*i as usize],
            Expr::GlobalGet(g) => self.global_type(*g),
            Expr::Un(op, _) => un_type(*op),
            Expr::Bin(op, ..) => bin_type(*op),
            Expr::Load { op, .. } => load_type(*op),
            Expr::Select { then, .. } => self.expr_type(then),
        }
    }

    // -----------------------------------------------------------------
    // The module.

    fn module_body(&self) -> String {
        let m = self.module;
        let mut funcs = String::new();
        for (i, func) in self.funcs.iter().enumerate() {
            let idx = m.num_imported_funcs() + i as u32;
            funcs.push('\n');
            funcs.push_str(&self.function(idx, func));
        }
        let mut imports = String::new();
        for i in 0..m.imported_funcs.len() {
            imports.push('\n');
            imports.push_str(&self.import_function(i as u32));
        }
        let instance = self.instance();
        let mut dispatch = String::new();
        let dispatchers = self.dispatchers.borrow().clone();
        for (key, (id, type_idx)) in dispatchers {
            dispatch.push('\n');
            dispatch.push_str(&self.dispatcher(&key, id, type_idx));
        }
        let mut out = String::new();
        out.push_str(&funcs);
        out.push_str(&imports);
        out.push_str(&dispatch);
        out.push('\n');
        out.push_str(&instance);
        out
    }

    /// The function of import `i`: the host's `NAME_import`, or the bundled WASI.
    fn import_function(&self, i: u32) -> String {
        let m = self.module;
        let imp = &m.imported_funcs[i as usize];
        let ty = &m.types[imp.type_idx as usize];
        let mut params = Vec::new();
        for (k, t) in ty.params.iter().enumerate() {
            params.push(format!("a{k}"));
            if *t == ValType::I64 {
                params.push(format!("a{k}h"));
            }
        }
        let mut w = AwkWriter::new(0);
        let locals: Vec<String> = if self.mode == Mode::Library {
            ["args", "r", "lo"].map(String::from).to_vec()
        } else {
            Vec::new()
        };
        w.open(header(&self.func_name(i), &params, &locals));
        if self.mode == Mode::Library {
            w.open(format!("if ({}IH{i}) {{", self.p));
            for (k, t) in ty.params.iter().enumerate() {
                let value = match t {
                    ValType::I64 => format!("{}(a{k}, a{k}h)", self.rt("I64Str")),
                    _ => format!("a{k}"),
                };
                w.line(format!("args[{}] = {value}", k + 1));
            }
            w.line(format!(
                "r = {}import({}, {}, args)",
                self.api,
                awk_string(imp.module.as_bytes()),
                awk_string(imp.name.as_bytes())
            ));
            for (k, t) in ty.results.iter().enumerate().skip(1) {
                let src = format!("{}results[{}]", self.api, k + 1);
                match t {
                    ValType::I64 => {
                        w.line(format!("DEWASM_R{k} = {}({src})", self.rt("I64Parse")));
                        w.line(format!("DEWASM_R{k}h = {}", self.rv("H")));
                    }
                    _ => w.line(format!("DEWASM_R{k} = {src} * 1")),
                }
            }
            match ty.results.first() {
                None => w.line("return"),
                Some(ValType::I64) => {
                    w.line(format!("lo = {}(r)", self.rt("I64Parse")));
                    w.line(format!("DEWASM_H = {}", self.rv("H")));
                    w.line("return lo");
                }
                Some(_) => w.line("return r * 1"),
            }
            w.close("}");
        }
        let args = params.join(", ");
        if is_wasi_module(&imp.module) && self.default_wasi {
            let unit = format!("wasi/{}", imp.name);
            if bundler().has_unit(&unit) {
                self.use_unit(&unit);
                w.line(format!("return {}Wasi_{}({args})", self.p, imp.name));
            } else {
                // ENOSYS: the bundled WASI does not implement this function.
                w.line("return 52");
            }
        } else {
            w.line(format!(
                "return {}({})",
                self.rt("Trap"),
                awk_string(format!("unlinked import {}.{}", imp.module, imp.name).as_bytes())
            ));
        }
        w.close("}");
        w.finish()
    }

    /// Whether import `i` falls back to the bundled WASI when the host does not provide it.
    fn import_falls_back(&self, i: usize) -> bool {
        let imp = &self.module.imported_funcs[i];
        is_wasi_module(&imp.module) && self.default_wasi
    }

    fn instance(&self) -> String {
        let m = self.module;
        let p = &self.p;
        let api = &self.api;
        self.begin_function(&[], &[]);
        let mut w = AwkWriter::new(1);
        let mut wasi = false;
        for (i, imp) in m.imported_funcs.iter().enumerate() {
            let provided = format!(
                "(({} SUBSEP {}) in imports || {} in imports)",
                awk_string(imp.module.as_bytes()),
                awk_string(imp.name.as_bytes()),
                awk_string(imp.module.as_bytes())
            );
            if self.mode == Mode::Library {
                w.line(format!("{p}IH{i} = {provided}"));
            }
            if self.import_falls_back(i) {
                if bundler().has_unit(&format!("wasi/{}", imp.name)) {
                    wasi = true;
                }
                continue;
            }
            let check = if self.mode == Mode::Library {
                format!("{p}IH{i}")
            } else {
                "0".to_string()
            };
            w.open(format!("if (!{check}) {{"));
            w.line(format!(
                "{}({})",
                self.rt("LinkError"),
                awk_string(format!("missing import {}.{}", imp.module, imp.name).as_bytes())
            ));
            w.line("return 0");
            w.close("}");
        }
        w.line(format!("delete {}", self.mem()));
        match &m.memory {
            Some(mem) => {
                w.line(format!("{} = {}", self.mem_size(), mem.min_pages * 65536));
                w.line(format!(
                    "{} = {}",
                    self.rv("MX"),
                    mem.max_pages.unwrap_or(65536)
                ));
            }
            None => {
                w.line(format!("{} = 0", self.mem_size()));
                w.line(format!("{} = 0", self.rv("MX")));
            }
        }
        if wasi {
            // The bundled WASI is set up only when an import falls back to it.
            let cond: Vec<String> = m
                .imported_funcs
                .iter()
                .enumerate()
                .filter(|(i, f)| {
                    self.import_falls_back(*i) && bundler().has_unit(&format!("wasi/{}", f.name))
                })
                .map(|(i, _)| {
                    if self.mode == Mode::Library {
                        format!("!{p}IH{i}")
                    } else {
                        "1".to_string()
                    }
                })
                .collect();
            w.line(format!("if ({}) {p}WasiInit()", cond.join(" || ")));
        }
        for (i, g) in m.globals.iter().enumerate() {
            let idx = (m.imported_globals.len() + i) as u32;
            self.assign_value(&mut w, &self.global(idx), g.ty, &g.init);
        }
        for (i, t) in m.tables.iter().enumerate() {
            let idx = m.imported_tables.len() + i;
            w.line(format!("delete {p}T{idx}"));
            w.line(format!("{p}TN{idx} = {}", t.min));
        }
        for (i, elem) in m.elems.iter().enumerate() {
            let items: Vec<String> = elem
                .items
                .iter()
                .map(|item| match item {
                    ElemItem::Func(f) => (f + 1).to_string(),
                    ElemItem::Null => "0".to_string(),
                    ElemItem::Global(_) => "0".to_string(),
                })
                .collect();
            match &elem.kind {
                ElemKind::Declared => {}
                ElemKind::Passive => {
                    w.line(format!("delete {p}E{i}"));
                    w.line(format!("{p}EN{i} = 0"));
                    for chunk in items.chunks(DATA_CHUNK) {
                        w.line(format!(
                            "{p}EN{i} = {}({p}E{i}, {p}EN{i}, \"{}\")",
                            self.rt("DataBytes"),
                            chunk.join(",")
                        ));
                    }
                }
                ElemKind::Active {
                    table_index,
                    offset,
                } => {
                    let off = self.i32_value(offset);
                    self.flush_pre(&mut w);
                    w.line(format!("delete {p}E"));
                    w.line(format!("{p}EN = 0"));
                    for chunk in items.chunks(DATA_CHUNK) {
                        w.line(format!(
                            "{p}EN = {}({p}E, {p}EN, \"{}\")",
                            self.rt("DataBytes"),
                            chunk.join(",")
                        ));
                    }
                    w.line(format!(
                        "{}({p}T{table_index}, {p}TN{table_index}, {p}E, {p}EN, {off}, 0, {p}EN)",
                        self.rt("TableInit")
                    ));
                    w.line("if (DEWASM_TRAP) return 0");
                }
            }
        }
        let mut written: Vec<(u64, u64)> = Vec::new();
        for (i, data) in m.datas.iter().enumerate() {
            match &data.offset {
                None => {
                    w.line(format!("delete {p}D{i}"));
                    w.line(format!("{p}DN{i} = 0"));
                    for chunk in data.data.chunks(DATA_CHUNK) {
                        w.line(format!(
                            "{p}DN{i} = {}({p}D{i}, {p}DN{i}, \"{}\")",
                            self.rt("DataBytes"),
                            byte_list(chunk)
                        ));
                    }
                }
                Some(offset) => {
                    let off = self.i32_value(offset);
                    self.flush_pre(&mut w);
                    let len = data.data.len() as u64;
                    // The whole segment is checked first, so a trap writes none of it.
                    w.open(format!("if ({off} + {len} > {}) {{", self.mem_size()));
                    w.line(format!("{}()", self.rt("Oob")));
                    w.line("return 0");
                    w.close("}");
                    match offset {
                        Expr::I32Const(c) => {
                            let start = u64::from(*c);
                            let fresh = !written
                                .iter()
                                .any(|(s, e)| start < *e && *s < start + len.max(1));
                            self.data_words(&mut w, start, &data.data, fresh);
                            written.push((start, start + len));
                        }
                        _ => {
                            w.line(format!("delete {p}E"));
                            w.line(format!("{p}EN = 0"));
                            for chunk in data.data.chunks(DATA_CHUNK) {
                                w.line(format!(
                                    "{p}EN = {}({p}E, {p}EN, \"{}\")",
                                    self.rt("DataBytes"),
                                    byte_list(chunk)
                                ));
                            }
                            w.line(format!(
                                "{}({p}E, {p}EN, {off}, 0, {p}EN)",
                                self.rt("MemInit")
                            ));
                            written.push((0, u64::MAX));
                        }
                    }
                }
            }
        }
        if let Some(start) = m.start {
            w.line(format!("{}()", self.func_name(start)));
        }
        w.line("return !DEWASM_TRAP");
        let body = w.finish();
        let vars = self.f.vars.take();

        let mut w = AwkWriter::new(0);
        let vars: Vec<String> = vars.into_iter().collect();
        w.open(header(&format!("{p}Inst"), &["imports".to_string()], &vars));
        w.line(format!("{}()", self.rv("Init")));
        let mut out = w.finish();
        out.push_str(&body);
        out.push_str("}\n\n");

        let mut w = AwkWriter::new(0);
        w.line("# Instantiate the module; IMPORTS holds a true value under each import the host serves.");
        w.line(
            "# The key of one is its module and its name, or its module for all of that module.",
        );
        w.line("# The result is 1, or 0 when it trapped or failed to link.");
        w.open(format!("function {api}instantiate(imports,  r) {{"));
        w.line("if (!DEWASM_NEST++) DEWASM_TRAP = 0");
        w.line(format!("r = {p}Inst(imports)"));
        w.line("DEWASM_NEST--");
        w.line("return r");
        w.close("}");
        w.line("");
        out.push_str(&w.finish());
        out.push_str(&self.dispatch_exports());
        out
    }

    /// The words of a data segment at the constant address `start`.
    /// A word of zeros is skipped when no earlier segment wrote where it goes.
    /// The bytes before the first whole word and after the last are stored one by one.
    fn data_words(&self, w: &mut AwkWriter, start: u64, data: &[u8], fresh: bool) {
        let end = start + data.len() as u64;
        let first = start.div_ceil(4) * 4;
        let last = (end / 4) * 4;
        let byte = |w: &mut AwkWriter, a: u64| {
            let b = data[(a - start) as usize];
            w.line(format!("{}({a}, {b})", self.rt("S8")));
        };
        if first >= last {
            for a in start..end {
                byte(w, a);
            }
            return;
        }
        for a in start..first {
            byte(w, a);
        }
        let words: Vec<String> = data[(first - start) as usize..(last - start) as usize]
            .chunks(4)
            .map(|c| {
                let v = u32::from_le_bytes([c[0], c[1], c[2], c[3]]);
                if v == 0 {
                    String::new()
                } else {
                    v.to_string()
                }
            })
            .collect();
        for (k, chunk) in words.chunks(DATA_CHUNK).enumerate() {
            if fresh && chunk.iter().all(String::is_empty) {
                continue;
            }
            w.line(format!(
                "{}({}, \"{}\", {})",
                self.rt("DataWords"),
                first / 4 + (k * DATA_CHUNK) as u64,
                chunk.join(","),
                u8::from(fresh)
            ));
        }
        for a in last..end {
            byte(w, a);
        }
    }

    /// The exported interface: `invoke`, `global`, and the memory accessors.
    fn dispatch_exports(&self) -> String {
        let m = self.module;
        let p = &self.p;
        let api = &self.api;
        let mut out = String::new();
        self.begin_function(&[], &[]);
        let mut w = AwkWriter::new(1);
        for export in &m.exports {
            let ExportKind::Func(f) = export.kind else {
                continue;
            };
            let ty = m.func_type(f);
            w.open(format!(
                "if (name == {}) {{",
                awk_string(export.name.as_bytes())
            ));
            let mut args = Vec::new();
            for (k, t) in ty.params.iter().enumerate() {
                match t {
                    ValType::I64 => {
                        let lo = self.var(format!("a{k}"));
                        w.line(format!("{lo} = {}(args[{}])", self.rt("I64Parse"), k + 1));
                        w.line(format!("{lo}h = {}", self.rv("H")));
                        self.var(format!("a{k}h"));
                        args.push(lo.clone());
                        args.push(format!("{lo}h"));
                    }
                    _ => args.push(format!("args[{}] * 1", k + 1)),
                }
            }
            w.line(format!("r = {}({})", self.func_name(f), args.join(", ")));
            w.line("if (DEWASM_TRAP) return 0");
            let value = |k: usize, t: ValType| -> String {
                let (lo, hi) = if k == 0 {
                    ("r".to_string(), "DEWASM_H".to_string())
                } else {
                    (format!("DEWASM_R{k}"), format!("DEWASM_R{k}h"))
                };
                match t {
                    ValType::I64 => format!("{}({lo}, {hi})", self.rt("I64Str")),
                    _ => format!("{lo} * 1"),
                }
            };
            if ty.results.len() > 1 {
                for (k, t) in ty.results.iter().enumerate().rev() {
                    w.line(format!("{api}results[{}] = {}", k + 1, value(k, *t)));
                }
                w.line(format!("return {api}results[1]"));
            } else if let Some(t) = ty.results.first() {
                w.line(format!("return {}", value(0, *t)));
            } else {
                w.line("return");
            }
            w.close("}");
        }
        w.line(format!(
            "return {}(\"no exported function \" name)",
            self.rt("LinkError")
        ));
        let body = w.finish();
        let mut locals = vec!["r".to_string()];
        locals.extend(self.f.vars.take());
        let params = ["name", "args"].map(String::from);
        out.push_str(&header(&format!("{p}Dispatch"), &params, &locals));
        out.push('\n');
        out.push_str(&body);
        out.push_str("}\n\n");

        let mut w = AwkWriter::new(0);
        w.line("# Call the exported function NAME with ARGS[1], ARGS[2], ...");
        w.line("# An i64 is a decimal string, and every other value a number.");
        w.line(format!(
            "# A trap leaves `DEWASM_TRAP` set; several results are in `{api}results`."
        ));
        w.open(format!("function {api}invoke(name, args,  r, d) {{"));
        w.line("if (!DEWASM_NEST++) DEWASM_TRAP = 0");
        w.line("d = DEWASM_DEPTH");
        w.line(format!("r = {p}Dispatch(name, args)"));
        w.line("DEWASM_DEPTH = d");
        w.line("DEWASM_NEST--");
        w.line("return r");
        w.close("}");
        w.line("");
        w.line("# The value of the exported global NAME, an i64 as a decimal string.");
        w.open(format!("function {api}global(name) {{"));
        for export in &m.exports {
            let ExportKind::Global(g) = export.kind else {
                continue;
            };
            let value = match self.global_type(g) {
                ValType::I64 => format!(
                    "{}({}, {}h)",
                    self.rt("I64Str"),
                    self.global(g),
                    self.global(g)
                ),
                _ => format!("{} * 1", self.global(g)),
            };
            w.line(format!(
                "if (name == {}) return {value}",
                awk_string(export.name.as_bytes())
            ));
        }
        w.close("}");
        if m.memory.is_some() {
            w.line("");
            w.line("# The memory, a byte or an i32 at a time; an access out of bounds traps.");
            w.open(format!("function {api}load8(a) {{"));
            w.line(format!("return {}(a)", self.rt("L8")));
            w.close("}");
            w.open(format!("function {api}load32(a) {{"));
            w.line(format!("return {}(a)", self.rt("L32")));
            w.close("}");
            w.open(format!("function {api}store8(a, v) {{"));
            w.line(format!("{}(a, v)", self.rt("S8")));
            w.close("}");
            w.open(format!("function {api}store32(a, v) {{"));
            w.line(format!("{}(a, v)", self.rt("S32")));
            w.close("}");
        }
        out.push_str(&w.finish());
        out
    }

    /// The dispatcher of `call_indirect` for one function type.
    /// A table entry is a function index plus 1, 0 for null, and -1 past the table's end.
    fn dispatcher(&self, _key: &str, id: usize, type_idx: u32) -> String {
        let m = self.module;
        let ty = &m.types[type_idx as usize];
        let want = type_key(ty, dewasm_backend::val_name);
        let mut params = Vec::new();
        for (k, t) in ty.params.iter().enumerate() {
            params.push(format!("a{k}"));
            if *t == ValType::I64 {
                params.push(format!("a{k}h"));
            }
        }
        let args = params.join(", ");
        let total = m.num_imported_funcs() as usize + m.funcs.len();
        let candidates: Vec<u32> = (0..total as u32)
            .filter(|f| type_key(m.func_type(*f), dewasm_backend::val_name) == want)
            .collect();
        let mut w = AwkWriter::new(0);
        let mut all = vec!["f".to_string()];
        all.extend(params.iter().cloned());
        w.open(header(&format!("{}CallI{id}", self.p), &all, &[]));
        self.dispatch_tree(&mut w, &candidates, &args);
        w.line(format!(
            "if (f < 0) return {}(\"undefined element\")",
            self.rt("Trap")
        ));
        w.line(format!(
            "if (f == 0) return {}(\"uninitialized element\")",
            self.rt("Trap")
        ));
        w.line(format!(
            "return {}(\"indirect call type mismatch\")",
            self.rt("Trap")
        ));
        w.close("}");
        w.finish()
    }

    /// A binary search over the table entries of `candidates`, which are function indices.
    fn dispatch_tree(&self, w: &mut AwkWriter, candidates: &[u32], args: &str) {
        if candidates.len() <= 4 {
            for f in candidates {
                w.line(format!(
                    "if (f == {}) return {}({args})",
                    f + 1,
                    self.func_name(*f)
                ));
            }
            return;
        }
        let mid = candidates.len() / 2;
        w.open(format!("if (f < {}) {{", candidates[mid] + 1));
        self.dispatch_tree(w, &candidates[..mid], args);
        w.middle("} else {");
        self.dispatch_tree(w, &candidates[mid..], args);
        w.close("}");
    }

    // -----------------------------------------------------------------
    // Functions.

    fn begin_function(&self, locals: &[ValType], results: &[ValType]) {
        self.f.vars.borrow_mut().clear();
        *self.f.locals.borrow_mut() = locals.to_vec();
        *self.f.results.borrow_mut() = results.to_vec();
        self.f.pre.borrow_mut().clear();
        self.f.scratch.set(0);
        self.f.br_labels.borrow_mut().clear();
        self.f.loops.borrow_mut().clear();
        *self.f.innermost.borrow_mut() = None;
        self.f.counted.set(false);
    }

    fn function(&self, idx: u32, func: &Func) -> String {
        let ty = &self.module.types[func.type_idx as usize];
        let mut locals = ty.params.clone();
        locals.extend(&func.locals);
        self.begin_function(&locals, &ty.results);
        self.f.counted.set(self.deep[idx as usize]);
        Stmt::any(&func.body, &mut |s| {
            if let Stmt::Loop { label, .. } = s {
                self.f.loops.borrow_mut().insert(label.id);
            }
            false
        });
        let mut bw = AwkWriter::new(1);
        if self.f.counted.get() {
            bw.line(format!(
                "if (++DEWASM_DEPTH > {DEPTH_LIMIT}) return {}()",
                self.rt("Exhaust")
            ));
        }
        let mut guarded = false;
        let mut ret = false;
        let mut pending = false;
        self.emit_seq(
            &mut bw,
            &func.body,
            &mut guarded,
            &mut ret,
            &mut pending,
            &[],
        );
        if !ret && self.f.counted.get() {
            bw.line("DEWASM_DEPTH--");
        }
        let body = bw.finish();

        let mut params = Vec::new();
        for (i, t) in ty.params.iter().enumerate() {
            params.push(format!("l{i}"));
            if *t == ValType::I64 {
                params.push(format!("l{i}h"));
            }
        }
        let vars: Vec<String> = self
            .f
            .vars
            .take()
            .into_iter()
            .filter(|v| !params.contains(v))
            .collect();
        let (body, vars) = spill(body, params.len(), vars);
        let mut out = header(&self.func_name(idx), &params, &vars);
        out.push('\n');
        out.push_str(&body);
        out.push_str("}\n");
        out
    }

    /// Emit a `return` of `values`.
    fn emit_return(&self, w: &mut AwkWriter, values: &[Expr]) {
        let mut rendered = Vec::new();
        for v in values {
            rendered.push(self.value(v));
        }
        self.flush_pre(w);
        for (k, (lo, hi)) in rendered.iter().enumerate().skip(1) {
            w.line(format!("DEWASM_R{k} = {lo}"));
            if let Some(hi) = hi {
                w.line(format!("DEWASM_R{k}h = {hi}"));
            }
        }
        if let Some((_, Some(hi))) = rendered.first() {
            w.line(format!("DEWASM_H = {hi}"));
        }
        if self.f.counted.get() {
            w.line("DEWASM_DEPTH--");
        }
        match rendered.first() {
            Some((lo, _)) => w.line(format!("return {lo}")),
            None => w.line("return"),
        }
    }

    /// A value of any type: an i32 masked, a float, or the two words of an i64.
    fn value(&self, e: &Expr) -> (String, Option<String>) {
        match self.expr_type(e) {
            ValType::I64 => {
                let (lo, hi) = self.i64(e);
                (lo, Some(hi))
            }
            ValType::F32 | ValType::F64 => (self.float(e), None),
            _ => (self.i32_value(e), None),
        }
    }

    /// Assign the value `e` of type `ty` to the variable `dst` (and `dst`h for an i64).
    fn assign_value(&self, w: &mut AwkWriter, dst: &str, ty: ValType, e: &Expr) {
        if ty == ValType::I64 {
            let (lo, hi) = self.i64(e);
            let dh = self.hi_of(dst);
            self.assign_pair(w, dst, &dh, lo, hi);
        } else {
            let v = match ty {
                ValType::F32 | ValType::F64 => self.float(e),
                _ => self.i32_value(e),
            };
            self.flush_pre(w);
            w.line(format!("{dst} = {v}"));
        }
    }

    /// Assign the words `lo` and `hi` to `dst` and `dh`, reading each word before it changes.
    fn assign_pair(&self, w: &mut AwkWriter, dst: &str, dh: &str, lo: String, hi: String) {
        if !mentions(&hi, dst) {
            self.flush_pre(w);
            w.line(format!("{dst} = {lo}"));
            w.line(format!("{dh} = {hi}"));
        } else if !mentions(&lo, dh) {
            self.flush_pre(w);
            w.line(format!("{dh} = {hi}"));
            w.line(format!("{dst} = {lo}"));
        } else {
            let u = self.scratch();
            self.pre(format!("{u} = {hi}"));
            self.flush_pre(w);
            w.line(format!("{dst} = {lo}"));
            w.line(format!("{dh} = {u}"));
        }
    }

    /// Emit a referenced loop as `while (1)`.
    /// A branch to the loop is `continue`, and one to a label in `exits` is `break`.
    /// A branch from a nested `while` sets `br` instead.
    /// The loop then repeats while `br` is its label.
    fn emit_while(
        &self,
        w: &mut AwkWriter,
        label: u32,
        body: &[Stmt],
        exits: &[u32],
        pending: &mut bool,
    ) -> BTreeSet<u32> {
        let outer = self.f.innermost.replace(Some((label, exits.to_vec())));
        w.open("while (1) {");
        let mut inner_guarded = false;
        let mut body_ret = false;
        let inner = self.emit_seq(w, body, &mut inner_guarded, &mut body_ret, pending, &[]);
        if !body_ret {
            if self.f.br_labels.borrow().contains(&label) {
                w.line(format!("if (br != {label}) break"));
                w.line("br = 0");
            } else {
                w.line("break");
            }
        }
        w.close("}");
        self.f.innermost.replace(outer);
        inner
    }

    /// Emit a statement sequence, threading `guarded`, `ret`, and `pending`.
    /// `guarded` says whether a preceding statement may have left a branch pending in `br`.
    /// A guarded run of statements sits inside one `if (br == 0)`.
    /// A statement that can leave `br` set closes it; the next statement opens a new one.
    /// `ret` says whether every path through the current block has returned.
    /// The rest of the sequence is then dropped.
    /// A `break` or `continue` also ends the paths through it, so it counts as a return here.
    /// `pending` says whether a trap may have happened since the last read of `DEWASM_TRAP`.
    /// `tail` holds the labels whose end is where the sequence ends.
    /// Returns the labels the sequence sets `br` to without binding them.
    fn emit_seq(
        &self,
        w: &mut AwkWriter,
        stmts: &[Stmt],
        guarded: &mut bool,
        ret: &mut bool,
        pending: &mut bool,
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
                self.var("br".to_string());
                w.open("if (br == 0) {");
                open = true;
            }
            let r: &mut bool = if open { &mut guard_ret } else { &mut *ret };
            let may_set = match stmt {
                Stmt::Block { label, body } => {
                    let mut inner_guarded = false;
                    let mut inner =
                        self.emit_seq(w, body, &mut inner_guarded, r, pending, &with(label.id));
                    if !*r {
                        self.marker(w, label.id);
                    }
                    *pending |= self.seq_may_trap(body);
                    inner.remove(&label.id);
                    let escapes = !inner.is_empty();
                    free.extend(inner);
                    escapes
                }
                Stmt::Loop { label, body } => {
                    let mut inner = if !label.referenced {
                        let mut inner_guarded = false;
                        self.emit_seq(w, body, &mut inner_guarded, r, pending, at_end)
                    } else {
                        self.emit_while(w, label.id, body, at_end, pending)
                    };
                    *pending |= self.seq_may_trap(body);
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
                    let c = self.cond(cond);
                    self.flush_pre(w);
                    w.open(format!("if ({c}) {{"));
                    let arm_pending = *pending || self.expr_may_trap(cond);
                    let (mut tg, mut tr, mut tp) = (false, false, arm_pending);
                    let ends = with(label.id);
                    let mut inner = self.emit_seq(w, then, &mut tg, &mut tr, &mut tp, &ends);
                    let mut er = false;
                    if els.iter().any(stmt_emits) {
                        w.middle("} else {");
                        let (mut eg, mut ep) = (false, arm_pending);
                        inner.extend(self.emit_seq(w, els, &mut eg, &mut er, &mut ep, &ends));
                    }
                    w.close("}");
                    *r = tr && er;
                    if !*r {
                        self.marker(w, label.id);
                    }
                    *pending = arm_pending || self.seq_may_trap(then) || self.seq_may_trap(els);
                    inner.remove(&label.id);
                    let escapes = !inner.is_empty();
                    free.extend(inner);
                    escapes
                }
                _ => {
                    self.f.leaf_labels.borrow_mut().clear();
                    *r = self.simple_stmt(w, stmt, pending);
                    let set = self.f.leaf_labels.take();
                    let may_set = !set.is_empty();
                    free.extend(set);
                    may_set
                }
            };
            if may_set {
                *guarded = true;
                if open {
                    w.close("}");
                    open = false;
                    guard_ret = false;
                }
            }
        }
        if open {
            w.close("}");
        }
        free
    }

    /// The end of a block or `if` whose label a branch sets `br` to: the branch is complete there.
    fn marker(&self, w: &mut AwkWriter, label: u32) {
        if !self.f.br_labels.borrow().contains(&label) {
            return;
        }
        w.line(format!("if (br == {label}) br = 0"));
    }

    /// Emit a branch; returns whether it leaves the current `while` or function.
    /// A branch back to a loop reads `DEWASM_TRAP` first when a trap may be pending.
    /// Otherwise a trapped loop could run forever.
    fn branch(&self, w: &mut AwkWriter, target: &BrTarget, pending: bool) -> bool {
        match target {
            BrTarget::Return { values } => {
                self.emit_return(w, values);
                true
            }
            BrTarget::Label { label, assigns, .. } => {
                if pending && self.f.loops.borrow().contains(label) {
                    w.line(self.trap_check());
                }
                for (dst, src) in assigns {
                    let d = self.temp(*dst);
                    let s = self.temp(*src);
                    if dst.ty == ValType::I64 {
                        let dh = self.hi_of(&d);
                        let sh = self.hi_of(&s);
                        w.line(format!("{d} = {s}"));
                        w.line(format!("{dh} = {sh}"));
                    } else {
                        w.line(format!("{d} = {s}"));
                    }
                }
                match &*self.f.innermost.borrow() {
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
        self.var("br".to_string());
        self.f.br_labels.borrow_mut().insert(label);
        self.f.leaf_labels.borrow_mut().insert(label);
    }

    /// Render `args` for a call, each as a list of words.
    /// When an argument can trap, every argument becomes an atom.
    /// The call then runs only after `DEWASM_TRAP` is read.
    fn call_args(&self, args: &[Expr]) -> (Vec<String>, bool) {
        let traps = args.iter().any(|a| self.expr_may_trap(a));
        let mut out = Vec::new();
        for a in args {
            let (lo, hi) = self.value(a);
            if traps {
                out.push(self.atom(lo));
                if let Some(hi) = hi {
                    out.push(self.atom(hi));
                }
            } else {
                out.push(lo);
                out.extend(hi);
            }
        }
        (out, traps)
    }

    /// Emit a statement with an effect a trap must prevent, after its operands.
    /// `operands` renders them as atoms when they can trap, and returns whether they can.
    fn effect(&self, w: &mut AwkWriter, pending: &mut bool, operands_trap: bool) {
        self.flush_pre(w);
        if *pending || operands_trap {
            w.line(self.trap_check());
            *pending = false;
        }
    }

    /// Emit a statement that holds no statement sequence.
    /// Returns whether every path through it returns.
    fn simple_stmt(&self, w: &mut AwkWriter, stmt: &Stmt, pending: &mut bool) -> bool {
        match stmt {
            Stmt::Assign { dst, expr } => {
                let d = self.temp(*dst);
                self.assign_value(w, &d, dst.ty, expr);
                *pending |= self.expr_may_trap(expr);
            }
            Stmt::LocalSet { idx, expr } => {
                let ty = self.f.locals.borrow()[*idx as usize];
                let d = self.local(*idx);
                self.assign_value(w, &d, ty, expr);
                *pending |= self.expr_may_trap(expr);
            }
            Stmt::GlobalSet { idx, expr } => {
                let traps = self.expr_may_trap(expr);
                let (lo, hi) = self.value(expr);
                let (lo, hi) = if traps {
                    (self.atom(lo), hi.map(|h| self.atom(h)))
                } else {
                    (lo, hi)
                };
                self.effect(w, pending, traps);
                let g = self.global(*idx);
                match hi {
                    Some(hi) => {
                        let gh = format!("{g}h");
                        let (lo, hi) = (self.atom(lo), self.atom(hi));
                        self.flush_pre(w);
                        w.line(format!("{g} = {lo}"));
                        w.line(format!("{gh} = {hi}"));
                    }
                    None => w.line(format!("{g} = {lo}")),
                }
            }
            Stmt::Store {
                op,
                addr,
                value,
                offset,
            } => self.store(w, *op, addr, value, *offset, pending),
            Stmt::Br(target) => {
                self.flush_pre(w);
                return self.branch(w, target, *pending);
            }
            Stmt::BrIf { cond, target } => {
                let c = self.cond(cond);
                self.flush_pre(w);
                w.open(format!("if ({c}) {{"));
                self.branch(w, target, *pending || self.expr_may_trap(cond));
                w.close("}");
                *pending |= self.expr_may_trap(cond);
            }
            Stmt::BrTable {
                index,
                targets,
                default,
            } => {
                *pending |= self.expr_may_trap(index);
                return self.br_table(w, index, targets, default, *pending);
            }
            Stmt::Return { values } => {
                self.emit_return(w, values);
                return true;
            }
            Stmt::Call {
                func,
                args,
                results,
            } => {
                let (args, traps) = self.call_args(args);
                self.effect(w, pending, traps);
                let call = format!("{}({})", self.func_name(*func), args.join(", "));
                self.assign_results(w, results, call);
                *pending = self.may_trap[*func as usize];
                self.unwind_check(w, pending);
            }
            Stmt::CallIndirect {
                type_idx,
                table_index,
                index,
                args,
                results,
            } => {
                let i = self.atom(self.i32_value(index));
                let (args, traps) = self.call_args(args);
                self.effect(w, pending, traps || self.expr_may_trap(index));
                let ty = &self.module.types[*type_idx as usize];
                let key = type_key(ty, dewasm_backend::val_name);
                let id = {
                    let mut d = self.dispatchers.borrow_mut();
                    let n = d.len();
                    d.entry(key).or_insert((n, *type_idx)).0
                };
                let p = &self.p;
                let entry = format!("({i} < {p}TN{table_index} ? {p}T{table_index}[{i}] + 0 : -1)");
                let comma = if args.is_empty() { "" } else { ", " };
                let call = format!("{p}CallI{id}({entry}{comma}{})", args.join(", "));
                self.use_unit("rt/Trap");
                self.assign_results(w, results, call);
                *pending = true;
                self.unwind_check(w, pending);
            }
            Stmt::MemoryGrow { dst, delta } => {
                let traps = self.expr_may_trap(delta);
                let mut d = self.i32_value(delta);
                if traps {
                    d = self.atom(d);
                }
                self.effect(w, pending, traps);
                let t = self.temp(*dst);
                w.line(format!("{t} = {}({d})", self.rt("MemGrow")));
            }
            Stmt::MemoryCopy { dst, src, len } => {
                let call = self.effect_call("MemCopy", &[dst, src, len], w, pending);
                w.line(call);
                *pending = true;
            }
            Stmt::MemoryFill { dst, val, len } => {
                let call = self.effect_call("MemFill", &[dst, val, len], w, pending);
                w.line(call);
                *pending = true;
            }
            Stmt::MemoryInit { seg, dst, src, len } => {
                let traps = [dst, src, len].iter().any(|e| self.expr_may_trap(e));
                let ops: Vec<String> = [dst, src, len]
                    .iter()
                    .map(|e| {
                        let v = self.i32_value(e);
                        if traps {
                            self.atom(v)
                        } else {
                            v
                        }
                    })
                    .collect();
                self.effect(w, pending, traps);
                let p = &self.p;
                w.line(format!(
                    "{}({p}D{seg}, {p}DN{seg}, {}, {}, {})",
                    self.rt("MemInit"),
                    ops[0],
                    ops[1],
                    ops[2]
                ));
                *pending = true;
            }
            Stmt::DataDrop { seg } => {
                self.effect(w, pending, false);
                let p = &self.p;
                w.line(format!("delete {p}D{seg}"));
                w.line(format!("{p}DN{seg} = 0"));
            }
            Stmt::TableInit {
                seg,
                table_index,
                dst,
                src,
                len,
            } => {
                let traps = [dst, src, len].iter().any(|e| self.expr_may_trap(e));
                let ops: Vec<String> = [dst, src, len]
                    .iter()
                    .map(|e| {
                        let v = self.i32_value(e);
                        if traps {
                            self.atom(v)
                        } else {
                            v
                        }
                    })
                    .collect();
                self.effect(w, pending, traps);
                let p = &self.p;
                w.line(format!(
                    "{}({p}T{table_index}, {p}TN{table_index}, {p}E{seg}, {p}EN{seg}, {}, {}, {})",
                    self.rt("TableInit"),
                    ops[0],
                    ops[1],
                    ops[2]
                ));
                *pending = true;
            }
            Stmt::TableCopy {
                dst_table,
                src_table,
                dst,
                src,
                len,
            } => {
                let traps = [dst, src, len].iter().any(|e| self.expr_may_trap(e));
                let ops: Vec<String> = [dst, src, len]
                    .iter()
                    .map(|e| {
                        let v = self.i32_value(e);
                        if traps {
                            self.atom(v)
                        } else {
                            v
                        }
                    })
                    .collect();
                self.effect(w, pending, traps);
                let p = &self.p;
                w.line(format!(
                    "{}({p}T{dst_table}, {p}TN{dst_table}, {p}T{src_table}, {p}TN{src_table}, {}, {}, {})",
                    self.rt("TableCopy"),
                    ops[0],
                    ops[1],
                    ops[2]
                ));
                *pending = true;
            }
            Stmt::ElemDrop { seg } => {
                self.effect(w, pending, false);
                let p = &self.p;
                w.line(format!("delete {p}E{seg}"));
                w.line(format!("{p}EN{seg} = 0"));
            }
            Stmt::Unreachable => {
                self.flush_pre(w);
                w.line(format!("{}(\"unreachable\")", self.rt("Trap")));
                *pending = true;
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

    /// The call of the memory unit `unit` on `operands`, after the trap check it needs.
    fn effect_call(
        &self,
        unit: &str,
        operands: &[&Expr],
        w: &mut AwkWriter,
        pending: &mut bool,
    ) -> String {
        let traps = operands.iter().any(|e| self.expr_may_trap(e));
        let ops: Vec<String> = operands
            .iter()
            .map(|e| {
                let v = self.i32_value(e);
                if traps {
                    self.atom(v)
                } else {
                    v
                }
            })
            .collect();
        self.effect(w, pending, traps);
        format!("{}({})", self.rt(unit), ops.join(", "))
    }

    /// A `br_table` whose targets are all plain labels reads `br` from a constant array.
    /// Otherwise it is an `if` chain over the index; it returns when every branch returns.
    fn br_table(
        &self,
        w: &mut AwkWriter,
        index: &Expr,
        targets: &[BrTarget],
        default: &BrTarget,
        pending: bool,
    ) -> bool {
        if targets.is_empty() {
            let i = self.i32_value(index);
            if self.expr_may_trap(index) {
                self.atom(format!("{i} + 0"));
            }
            self.flush_pre(w);
            return self.branch(w, default, pending);
        }
        let label_of = |t: &BrTarget| match t {
            BrTarget::Label { label, assigns, .. } if assigns.is_empty() => Some(*label),
            _ => None,
        };
        let idx = self.i32_value(index);
        let idx = if is_atom(&idx) {
            idx
        } else {
            let v = self.var("bt".to_string());
            self.pre(format!("{v} = {idx}"));
            v
        };
        self.flush_pre(w);
        let labels: Option<Vec<u32>> = targets.iter().map(label_of).collect();
        if let (Some(labels), Some(def)) = (labels, label_of(default)) {
            let loops = self.f.loops.borrow();
            let back = labels.iter().chain([&def]).any(|l| loops.contains(l));
            drop(loops);
            if pending && back {
                w.line(self.trap_check());
            }
            for label in labels.iter().chain([&def]) {
                self.set_br(*label);
            }
            let mut tables = self.tables.borrow_mut();
            let list = labels
                .iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(",");
            let id = match tables.iter().position(|t| *t == list) {
                Some(id) => id,
                None => {
                    tables.push(list.clone());
                    tables.len() - 1
                }
            };
            let p = &self.p;
            // The array is filled on first use, from the list of labels.
            w.line(format!(
                "if (!{p}BTN{id}) {p}BTN{id} = split(\"{list}\", {p}BT{id}, \",\")"
            ));
            w.line(format!(
                "br = {idx} < {} ? {p}BT{id}[{idx} + 1] + 0 : {def}",
                labels.len()
            ));
            return false;
        }
        let mut all_return = true;
        for (k, target) in targets.iter().enumerate() {
            if k == 0 {
                w.open(format!("if ({idx} == 0) {{"));
            } else {
                w.middle(format!("}} else if ({idx} == {k}) {{"));
            }
            all_return &= self.branch(w, target, pending);
        }
        w.middle("} else {");
        all_return &= self.branch(w, default, pending);
        w.close("}");
        all_return
    }

    fn assign_results(&self, w: &mut AwkWriter, results: &[Temp], call: String) {
        match results.first() {
            None => w.line(call),
            Some(r) => {
                let t = self.temp(*r);
                w.line(format!("{t} = {call}"));
                if r.ty == ValType::I64 {
                    let th = self.hi_of(&t);
                    w.line(format!("{th} = DEWASM_H"));
                }
            }
        }
        for (k, r) in results.iter().enumerate().skip(1) {
            let t = self.temp(*r);
            w.line(format!("{t} = DEWASM_R{k}"));
            if r.ty == ValType::I64 {
                let th = self.hi_of(&t);
                w.line(format!("{th} = DEWASM_R{k}h"));
            }
        }
    }

    // -----------------------------------------------------------------
    // Memory.

    /// The address of an access, with its base as an atom.
    fn address(&self, addr: &Expr, offset: u64) -> Addr {
        let base = self.i32_value(addr);
        Addr {
            base: self.atom(base),
            offset,
        }
    }

    /// The i32 at `a`: the word itself when the address is aligned and in bounds.
    fn load32(&self, a: &Addr) -> String {
        let (m, ms) = (self.mem(), self.mem_size());
        let at = a.at(0);
        if let Ok(c) = at.parse::<u64>() {
            if c % 4 == 0 {
                return format!(
                    "({} < {ms} ? {m}[{}] + 0 : {}({c}))",
                    c + 3,
                    c / 4,
                    self.rt("L32")
                );
            }
            return format!("{}({c})", self.rt("L32"));
        }
        format!(
            "({at} % 4 == 0 && {} < {ms} ? {m}[{at} / 4] + 0 : {}({at}))",
            a.last(3),
            self.rt("L32")
        )
    }

    /// The byte at `a`.
    fn load8(&self, a: &Addr) -> String {
        let (m, ms, p) = (self.mem(), self.mem_size(), self.rv("P"));
        let at = a.at(0);
        if let Ok(c) = at.parse::<u64>() {
            let shift = if c % 4 == 0 {
                String::new()
            } else {
                format!(" / {}", 1u64 << (8 * (c % 4)))
            };
            return format!(
                "({c} < {ms} ? int({m}[{}]{shift}) % 256 : {}())",
                c / 4,
                self.rt("Oob")
            );
        }
        format!(
            "({at} < {ms} ? int({m}[int({at} / 4)] / {p}[{at} % 4 * 8]) % 256 : {}())",
            self.rt("Oob")
        )
    }

    /// The i64 at `a`, as two atoms.
    fn load64(&self, a: &Addr) -> (String, String) {
        let (m, ms) = (self.mem(), self.mem_size());
        let at = a.at(0);
        let lo = self.scratch();
        let hi = self.hi_of(&lo);
        self.pre(format!(
            "if ({at} % 4 == 0 && {} < {ms}) {{ {lo} = {m}[{at} / 4] + 0; {hi} = {m}[{at} / 4 + 1] + 0 }} \
             else {{ {lo} = {}({at}); {hi} = {} }}",
            a.last(7),
            self.rt("L64"),
            self.rv("H")
        ));
        (lo, hi)
    }

    fn load_i32(&self, op: LoadOp, addr: &Expr, offset: u64) -> Rend {
        use LoadOp::*;
        let a = self.address(addr, offset);
        match op {
            I32Load | I64Load32U => Rend::full(self.load32(&a)),
            I32Load8U | I64Load8U => Rend::new(self.load8(&a), 0, 255),
            I32Load16U | I64Load16U => {
                Rend::new(format!("{}({})", self.rt("L16"), a.at(0)), 0, 65535)
            }
            I32Load8S => Rend::full(format!("{}({})", self.rt("Ext8S32"), self.load8(&a))),
            I32Load16S => Rend::full(format!(
                "{}({}({}))",
                self.rt("Ext16S32"),
                self.rt("L16"),
                a.at(0)
            )),
            _ => unreachable!("{op:?} is not an i32 load"),
        }
    }

    /// A store.
    /// When an operand can trap, both become atoms and `DEWASM_TRAP` is read before the store.
    fn store(
        &self,
        w: &mut AwkWriter,
        op: StoreOp,
        addr: &Expr,
        value: &Expr,
        offset: u64,
        pending: &mut bool,
    ) {
        use StoreOp::*;
        let traps = self.expr_may_trap(addr) || self.expr_may_trap(value);
        let a = self.address(addr, offset);
        let at = a.at(0);
        let (m, ms) = (self.mem(), self.mem_size());
        match op {
            I32Store | I64Store32 | F32Store => {
                let v = match op {
                    I32Store => self.i32_value(value),
                    I64Store32 => self.i64(value).0,
                    _ => format!("{}({})", self.rt("F32Bits"), self.float(value)),
                };
                let v = if traps { self.atom(v) } else { v };
                self.effect(w, pending, traps);
                if let Ok(c) = at.parse::<u64>() {
                    if c % 4 == 0 {
                        w.line(format!(
                            "if ({} < {ms}) {m}[{}] = {v}; else {}()",
                            c + 3,
                            c / 4,
                            self.rt("Oob")
                        ));
                    } else {
                        w.line(format!("{}({c}, {v})", self.rt("S32")));
                    }
                } else {
                    w.line(format!(
                        "if ({at} % 4 == 0 && {} < {ms}) {m}[{at} / 4] = {v}; else {}({at}, {v})",
                        a.last(3),
                        self.rt("S32")
                    ));
                }
            }
            I32Store8 | I64Store8 | I32Store16 | I64Store16 => {
                let v = match op {
                    I32Store8 | I32Store16 => self.i32_value(value),
                    _ => self.i64(value).0,
                };
                let v = if traps { self.atom(v) } else { v };
                self.effect(w, pending, traps);
                let unit = if matches!(op, I32Store8 | I64Store8) {
                    "S8"
                } else {
                    "S16"
                };
                w.line(format!("{}({at}, {v})", self.rt(unit)));
            }
            I64Store | F64Store => {
                let (lo, hi) = match op {
                    I64Store => self.i64(value),
                    _ => {
                        let lo = self.scratch();
                        self.pre(format!(
                            "{lo} = {}({})",
                            self.rt("F64Bits"),
                            self.float(value)
                        ));
                        (lo, self.rv("H"))
                    }
                };
                let (lo, hi) = (self.atom(lo), self.atom(hi));
                self.effect(w, pending, traps);
                w.line(format!(
                    "if ({at} % 4 == 0 && {} < {ms}) {{ {m}[{at} / 4] = {lo}; {m}[{at} / 4 + 1] = {hi} }} else {}({at}, {lo}, {hi})",
                    a.last(7),
                    self.rt("S64")
                ));
            }
        }
        *pending = true;
    }

    // -----------------------------------------------------------------
    // Expressions.

    /// An i32 expression, masked.
    fn i32_value(&self, e: &Expr) -> String {
        self.i32e(e, MaskContext::Masked).s
    }

    fn i32e(&self, e: &Expr, ctx: MaskContext) -> Rend {
        match e {
            Expr::I32Const(v) => Rend::new(v.to_string(), i128::from(*v), i128::from(*v)),
            Expr::Temp(t) => Rend::full(self.temp(*t)),
            Expr::LocalGet(i) => Rend::full(self.local(*i)),
            Expr::GlobalGet(g) => Rend::full(self.global(*g)),
            Expr::MemorySize => Rend::new(format!("({} / 65536)", self.mem_size()), 0, 65536),
            Expr::Load { op, addr, offset } => self.load_i32(*op, addr, *offset),
            Expr::Select { cond, then, els } => {
                let c = self.cond(cond);
                let t = self.i32e(then, MaskContext::Masked);
                let f = self.i32e(els, MaskContext::Masked);
                Rend::new(
                    format!("({c} ? {} : {})", t.s, f.s),
                    t.lo.min(f.lo),
                    t.hi.max(f.hi),
                )
            }
            Expr::Un(op, a) => self.un_i32(*op, a),
            Expr::Bin(op, a, b) => self.bin_i32(e, *op, a, b, ctx),
            Expr::I64Const(_) | Expr::F32Const(_) | Expr::F64Const(_) => {
                unreachable!("a {e:?} is not an i32")
            }
        }
    }

    fn un_i32(&self, op: UnOp, a: &Expr) -> Rend {
        use UnOp::*;
        match op {
            I32Eqz => Rend::bool(format!("({})", self.not_cond(a))),
            I64Eqz => Rend::bool(format!(
                "({})",
                self.cond(&Expr::Un(op, Box::new(a.clone())))
            )),
            I32Clz | I32Ctz | I32Popcnt => {
                let unit = match op {
                    I32Clz => "Clz32",
                    I32Ctz => "Ctz32",
                    _ => "Popcnt32",
                };
                Rend::new(format!("{}({})", self.rt(unit), self.i32_value(a)), 0, 32)
            }
            I32WrapI64 => Rend::full(self.i64(a).0),
            I32Extend8S | I32Extend16S => {
                let unit = if op == I32Extend8S {
                    "Ext8S32"
                } else {
                    "Ext16S32"
                };
                Rend::full(format!("{}({})", self.rt(unit), self.i32_value(a)))
            }
            I32TruncF32S | I32TruncF64S => self.call1("TruncS32", self.float(a)),
            I32TruncF32U | I32TruncF64U => self.call1("TruncU32", self.float(a)),
            I32TruncSatF32S | I32TruncSatF64S => self.call1("SatS32", self.float(a)),
            I32TruncSatF32U | I32TruncSatF64U => self.call1("SatU32", self.float(a)),
            I32ReinterpretF32 => self.call1("F32Bits", self.float(a)),
            _ => unreachable!("{op:?} does not yield an i32"),
        }
    }

    fn call1(&self, unit: &str, arg: String) -> Rend {
        Rend::full(format!("{}({arg})", self.rt(unit)))
    }

    /// The context an operand of `op` is rendered in.
    /// Only `+` and `-` take a value that may be negative or past 2^32.
    /// Every other operator works on masked values, so its operands are masked.
    fn operand_ctx(&self, op: BinOp, k: usize, sibling: &Expr, ctx: MaskContext) -> MaskContext {
        match op {
            BinOp::I32Add | BinOp::I32Sub => self.el.operand_context(op, k, sibling, ctx),
            _ => MaskContext::Masked,
        }
    }

    fn bin_i32(&self, e: &Expr, op: BinOp, a: &Expr, b: &Expr, ctx: MaskContext) -> Rend {
        use BinOp::*;
        if comparison(op).is_some() {
            return Rend::bool(format!("({})", self.cond(e)));
        }
        if op == I32And {
            if let Some((x, c)) = fold_and_chain(a, b) {
                return self.and_const(self.i32e(x, MaskContext::Masked), c as u32);
            }
        }
        let elide = self.el.elides_mask(e, ctx);
        let ra = self.i32e(a, self.operand_ctx(op, 0, b, ctx));
        match op {
            I32Shl | I32ShrU | I32ShrS => return self.shift_i32(e, op, ra, b, elide),
            _ => {}
        }
        let rb = self.i32e(b, self.operand_ctx(op, 1, a, ctx));
        let unless = |r: Rend| if elide { r } else { mask(r) };
        match op {
            I32Add => unless(Rend::new(
                format!("({} + {})", ra.s, rb.s),
                ra.lo + rb.lo,
                ra.hi + rb.hi,
            )),
            I32Sub => unless(Rend::new(
                format!("({} - {})", ra.s, rb.s),
                ra.lo - rb.hi,
                ra.hi - rb.lo,
            )),
            I32Mul => {
                let exact = ra.hi.saturating_mul(rb.hi) < ELISION_LIMIT
                    || [a, b]
                        .iter()
                        .any(|x| matches!(x, Expr::I32Const(c) if c.is_power_of_two()));
                if exact {
                    mask(Rend::new(
                        format!("({} * {})", ra.s, rb.s),
                        ra.lo * rb.lo,
                        ra.hi.saturating_mul(rb.hi),
                    ))
                } else {
                    Rend::full(format!("{}({}, {})", self.rt("Mul32"), ra.s, rb.s))
                }
            }
            I32DivU => match b {
                Expr::I32Const(c) if *c != 0 => Rend::new(
                    format!("int({} / {c})", ra.s),
                    ra.lo / i128::from(*c),
                    ra.hi / i128::from(*c),
                ),
                _ => Rend::new(
                    format!("{}({}, {})", self.rt("DivU32"), ra.s, rb.s),
                    0,
                    ra.hi,
                ),
            },
            I32RemU => match b {
                Expr::I32Const(c) if *c != 0 => Rend::new(
                    format!("({} % {c})", ra.s),
                    0,
                    (i128::from(*c) - 1).min(ra.hi),
                ),
                _ => Rend::new(
                    format!("{}({}, {})", self.rt("RemU32"), ra.s, rb.s),
                    0,
                    ra.hi,
                ),
            },
            I32DivS => Rend::full(format!("{}({}, {})", self.rt("DivS32"), ra.s, rb.s)),
            I32RemS => Rend::full(format!("{}({}, {})", self.rt("RemS32"), ra.s, rb.s)),
            I32And => Rend::new(
                format!("{}({}, {})", self.rt("And32"), ra.s, rb.s),
                0,
                ra.hi.min(rb.hi),
            ),
            I32Or | I32Xor => {
                let unit = if op == I32Or { "Or32" } else { "Xor32" };
                let top = ra.hi.max(rb.hi);
                let hi = if top <= 0 {
                    0
                } else {
                    (1i128 << (128 - top.leading_zeros())) - 1
                };
                Rend::new(
                    format!("{}({}, {})", self.rt(unit), ra.s, rb.s),
                    0,
                    hi.min(M32 - 1),
                )
            }
            I32Rotl | I32Rotr => {
                let unit = if op == I32Rotl { "Rotl32" } else { "Rotr32" };
                Rend::full(format!("{}({}, {})", self.rt(unit), ra.s, rb.s))
            }
            _ => unreachable!("{op:?} does not yield an i32"),
        }
    }

    /// `x & c` for a masked `x` and a constant `c`.
    fn and_const(&self, x: Rend, c: u32) -> Rend {
        let c64 = u64::from(c);
        if c == u32::MAX {
            return x;
        }
        if c == 0 {
            return Rend::new("0".to_string(), 0, 0);
        }
        if (c64 + 1).is_power_of_two() {
            if x.hi <= i128::from(c) && x.lo >= 0 {
                return x;
            }
            return Rend::new(format!("({} % {})", x.s, c64 + 1), 0, i128::from(c));
        }
        if c.is_power_of_two() {
            return Rend::new(format!("(int({} / {c}) % 2 * {c})", x.s), 0, i128::from(c));
        }
        let low = (!c64 & 0xffff_ffff) + 1;
        if low.is_power_of_two() {
            // A mask of the high bits takes the low ones away.
            let v = self.atom(x.s);
            return Rend::new(format!("({v} - {v} % {low})"), 0, i128::from(c));
        }
        Rend::new(
            format!("{}({}, {c})", self.rt("And32"), x.s),
            0,
            i128::from(c).min(x.hi),
        )
    }

    /// The count of a shift, reduced; `None` is a constant that reduces to 0.
    fn shift_count(&self, b: &Expr, bits: u32) -> Option<ShiftCount> {
        Some(match self.el.shift_count_mode(b, bits) {
            ShiftCountMode::Identity => return None,
            ShiftCountMode::Constant(c) => ShiftCount::Const(c),
            ShiftCountMode::InRange => ShiftCount::Var(self.i32_value(b)),
            ShiftCountMode::Masked => ShiftCount::Var(format!("{} % {bits}", self.i32_value(b))),
        })
    }

    fn shift_i32(&self, e: &Expr, op: BinOp, ra: Rend, b: &Expr, elide: bool) -> Rend {
        use BinOp::*;
        let _ = e;
        let Some(count) = self.shift_count(b, 32) else {
            return ra;
        };
        let p = self.rv("P");
        match (op, count) {
            (I32Shl, ShiftCount::Const(c)) => {
                let r = Rend::new(format!("({} * {})", ra.s, pow2(c)), ra.lo << c, ra.hi << c);
                if elide {
                    r
                } else {
                    mask(r)
                }
            }
            (I32Shl, ShiftCount::Var(k)) => Rend::full(format!("({} * {p}[{k}] % {M32S})", ra.s)),
            (I32ShrU, ShiftCount::Const(c)) => Rend::new(
                format!("int({} / {})", ra.s, pow2(c)),
                ra.lo >> c,
                ra.hi >> c,
            ),
            (I32ShrU, ShiftCount::Var(k)) => {
                Rend::new(format!("int({} / {p}[{k}])", ra.s), 0, ra.hi)
            }
            (I32ShrS, ShiftCount::Const(c)) => {
                if ra.hi < (1 << 31) {
                    return Rend::new(
                        format!("int({} / {})", ra.s, pow2(c)),
                        ra.lo >> c,
                        ra.hi >> c,
                    );
                }
                let v = self.atom(ra.s);
                Rend::full(format!(
                    "({v} >= 2147483648 ? int({v} / {}) + {} : int({v} / {}))",
                    pow2(c),
                    (1u64 << 32) - (1u64 << (32 - c)),
                    pow2(c)
                ))
            }
            (I32ShrS, ShiftCount::Var(k)) => {
                Rend::full(format!("{}({}, {k})", self.rt("ShrS32"), ra.s))
            }
            _ => unreachable!("{op:?} is not a 32-bit shift"),
        }
    }

    /// A float expression.
    fn float(&self, e: &Expr) -> String {
        match e {
            Expr::F32Const(bits) => self.f64_literal(f64::from(f32::from_bits(*bits)).to_bits()),
            Expr::F64Const(bits) => self.f64_literal(*bits),
            Expr::Temp(t) => self.temp(*t),
            Expr::LocalGet(i) => self.local(*i),
            Expr::GlobalGet(g) => self.global(*g),
            Expr::Load { op, addr, offset } => {
                let a = self.address(addr, *offset);
                match op {
                    LoadOp::F32Load => format!("{}({})", self.rt("F32FromBits"), self.load32(&a)),
                    _ => {
                        let (lo, hi) = self.load64(&a);
                        format!("{}({lo}, {hi})", self.rt("F64FromBits"))
                    }
                }
            }
            Expr::Select { cond, then, els } => {
                let c = self.cond(cond);
                format!("({c} ? {} : {})", self.float(then), self.float(els))
            }
            Expr::Un(op, a) => self.un_float(*op, a),
            Expr::Bin(op, a, b) => self.bin_float(*op, a, b),
            _ => unreachable!("{e:?} is not a float"),
        }
    }

    /// A double as an awk literal.
    /// awk has no literal for infinity or NaN, and mawk refuses a subnormal one.
    /// So those come from `Rt_Init`, and a subnormal from a product of exact factors.
    fn f64_literal(&self, bits: u64) -> String {
        let v = f64::from_bits(bits);
        if v.is_nan() {
            return self.rv("NAN");
        }
        if v.is_infinite() {
            return if v < 0.0 {
                format!("(-{})", self.rv("INF"))
            } else {
                self.rv("INF")
            };
        }
        let a = v.abs();
        let body = if a == 0.0 {
            "0".to_string()
        } else if a < f64::MIN_POSITIVE {
            format!(
                "({} * 2.2250738585072014e-308 / 4503599627370496)",
                a.to_bits()
            )
        } else {
            format!("{a:?}")
        };
        if v.is_sign_negative() {
            format!("(-{body})")
        } else {
            body
        }
    }

    fn un_float(&self, op: UnOp, a: &Expr) -> String {
        use UnOp::*;
        let f32 = |inner: String| format!("{}({inner})", self.rt("F32"));
        let call = |unit: &str, arg: String| format!("{}({arg})", self.rt(unit));
        match op {
            F32Abs | F64Abs => call("Abs", self.float(a)),
            F32Neg | F64Neg => format!("(-{})", self.float(a)),
            F32Ceil | F64Ceil => call("Ceil", self.float(a)),
            F32Floor | F64Floor => call("Floor", self.float(a)),
            F32Trunc | F64Trunc => call("Trunc", self.float(a)),
            F32Nearest | F64Nearest => call("Nearest", self.float(a)),
            F32Sqrt => f32(call("Sqrt", self.float(a))),
            F64Sqrt => call("Sqrt", self.float(a)),
            F32ConvertI32S => f32(call("Signed32", self.i32_value(a))),
            F32ConvertI32U => f32(self.i32_value(a)),
            F64ConvertI32S => call("Signed32", self.i32_value(a)),
            F64ConvertI32U => self.i32_value(a),
            F32ConvertI64S | F32ConvertI64U | F64ConvertI64S | F64ConvertI64U => {
                let unit = match op {
                    F32ConvertI64S => "CvtF32S64",
                    F32ConvertI64U => "CvtF32U64",
                    F64ConvertI64S => "CvtS64",
                    _ => "CvtU64",
                };
                let (lo, hi) = self.i64(a);
                format!("{}({lo}, {hi})", self.rt(unit))
            }
            F32DemoteF64 => f32(self.float(a)),
            // A double holding an f32 value is that value as an f64.
            F64PromoteF32 => self.float(a),
            F32ReinterpretI32 => call("F32FromBits", self.i32_value(a)),
            F64ReinterpretI64 => {
                let (lo, hi) = self.i64(a);
                format!("{}({lo}, {hi})", self.rt("F64FromBits"))
            }
            _ => unreachable!("{op:?} does not yield a float"),
        }
    }

    fn bin_float(&self, op: BinOp, a: &Expr, b: &Expr) -> String {
        use BinOp::*;
        let ra = self.float(a);
        let rb = self.float(b);
        let f32 = |inner: String| format!("{}({inner})", self.rt("F32"));
        let call = |unit: &str| format!("{}({ra}, {rb})", self.rt(unit));
        // A division by a constant other than 0 cannot end the program.
        let plain_divisor = match b {
            Expr::F32Const(bits) => f32::from_bits(*bits) != 0.0,
            Expr::F64Const(bits) => f64::from_bits(*bits) != 0.0,
            _ => false,
        };
        match op {
            F32Add => f32(format!("{ra} + {rb}")),
            F32Sub => f32(format!("{ra} - {rb}")),
            F32Mul => f32(format!("{ra} * {rb}")),
            F32Div if plain_divisor => f32(format!("{ra} / {rb}")),
            F32Div => f32(call("Fdiv")),
            F64Add => format!("({ra} + {rb})"),
            F64Sub => format!("({ra} - {rb})"),
            F64Mul => format!("({ra} * {rb})"),
            F64Div if plain_divisor => format!("({ra} / {rb})"),
            F64Div => call("Fdiv"),
            F32Min | F64Min => call("Fmin"),
            F32Max | F64Max => call("Fmax"),
            F32Copysign | F64Copysign => call("Copysign"),
            _ => unreachable!("{op:?} does not yield a float"),
        }
    }

    /// An i64 expression as its low and high words.
    /// Each word is an expression that reads only variables and calls no unit that sets `Rt_H`.
    /// A unit that returns two words is called before the statement, into scratch variables.
    fn i64(&self, e: &Expr) -> (String, String) {
        match e {
            Expr::I64Const(v) => ((v & 0xffff_ffff).to_string(), (v >> 32).to_string()),
            Expr::Temp(t) => {
                let v = self.temp(*t);
                let h = self.hi_of(&v);
                (v, h)
            }
            Expr::LocalGet(i) => {
                let v = self.local(*i);
                let h = self.hi_of(&v);
                (v, h)
            }
            Expr::GlobalGet(g) => {
                let v = self.global(*g);
                (v.clone(), format!("{v}h"))
            }
            Expr::Load { op, addr, offset } => {
                use LoadOp::*;
                match op {
                    I64Load => {
                        let a = self.address(addr, *offset);
                        self.load64(&a)
                    }
                    I64Load8U | I64Load16U | I64Load32U => {
                        (self.load_i32(*op, addr, *offset).s, "0".to_string())
                    }
                    I64Load8S | I64Load16S | I64Load32S => {
                        let a = self.address(addr, *offset);
                        let lo = match op {
                            I64Load8S => format!("{}({})", self.rt("Ext8S32"), self.load8(&a)),
                            I64Load16S => {
                                format!("{}({}({}))", self.rt("Ext16S32"), self.rt("L16"), a.at(0))
                            }
                            _ => self.load32(&a),
                        };
                        self.sign_extend(lo)
                    }
                    _ => unreachable!("{op:?} is not an i64 load"),
                }
            }
            Expr::Select { cond, then, els } => {
                let c = self.atom(format!("({})", self.cond(cond)));
                let (tl, th) = self.i64(then);
                let (fl, fh) = self.i64(els);
                (
                    format!("({c} ? {tl} : {fl})"),
                    format!("({c} ? {th} : {fh})"),
                )
            }
            Expr::Un(op, a) => self.un_i64(*op, a),
            Expr::Bin(op, a, b) => self.bin_i64(*op, a, b),
            _ => unreachable!("{e:?} is not an i64"),
        }
    }

    /// The i64 of the signed i32 `lo`.
    fn sign_extend(&self, lo: String) -> (String, String) {
        let lo = self.atom(lo);
        let hi = format!("({lo} >= 2147483648 ? 4294967295 : 0)");
        (lo, hi)
    }

    /// The words of a unit call that returns the low word and sets `Rt_H`.
    fn pair_call(&self, call: String) -> (String, String) {
        let lo = self.scratch();
        let hi = self.hi_of(&lo);
        self.pre(format!("{lo} = {call}"));
        self.pre(format!("{hi} = {}", self.rv("H")));
        (lo, hi)
    }

    fn un_i64(&self, op: UnOp, a: &Expr) -> (String, String) {
        use UnOp::*;
        let zero = || "0".to_string();
        match op {
            I64Clz | I64Ctz => {
                let unit = if op == I64Clz { "Clz64" } else { "Ctz64" };
                let (lo, hi) = self.i64(a);
                (format!("{}({lo}, {hi})", self.rt(unit)), zero())
            }
            I64Popcnt => {
                let (lo, hi) = self.i64(a);
                let unit = self.rt("Popcnt32");
                (format!("({unit}({lo}) + {unit}({hi}))"), zero())
            }
            I64ExtendI32U => (self.i32_value(a), zero()),
            I64ExtendI32S => self.sign_extend(self.i32_value(a)),
            I64Extend8S | I64Extend16S => {
                let unit = if op == I64Extend8S {
                    "Ext8S32"
                } else {
                    "Ext16S32"
                };
                let lo = format!("{}({})", self.rt(unit), self.i64(a).0);
                self.sign_extend(lo)
            }
            I64Extend32S => self.sign_extend(self.i64(a).0),
            I64TruncF32S | I64TruncF64S => {
                self.pair_call(format!("{}({})", self.rt("TruncS64"), self.float(a)))
            }
            I64TruncF32U | I64TruncF64U => {
                self.pair_call(format!("{}({})", self.rt("TruncU64"), self.float(a)))
            }
            I64TruncSatF32S | I64TruncSatF64S => {
                self.pair_call(format!("{}({})", self.rt("SatS64"), self.float(a)))
            }
            I64TruncSatF32U | I64TruncSatF64U => {
                self.pair_call(format!("{}({})", self.rt("SatU64"), self.float(a)))
            }
            I64ReinterpretF64 => {
                self.pair_call(format!("{}({})", self.rt("F64Bits"), self.float(a)))
            }
            _ => unreachable!("{op:?} does not yield an i64"),
        }
    }

    fn bin_i64(&self, op: BinOp, a: &Expr, b: &Expr) -> (String, String) {
        use BinOp::*;
        let (al, ah) = self.i64(a);
        if let (I64Shl | I64ShrU | I64ShrS, Expr::I64Const(c)) = (op, b) {
            return self.shift64_const(op, al, ah, (*c % 64) as u32);
        }
        let (bl, bh) = self.i64(b);
        match op {
            I64Add => {
                let lo = self.scratch();
                let hi = self.hi_of(&lo);
                self.pre(format!("{lo} = {al} + {bl}"));
                self.pre(format!("{hi} = ({ah} + {bh} + ({lo} >= {M32S})) % {M32S}"));
                self.pre(format!("if ({lo} >= {M32S}) {lo} -= {M32S}"));
                (lo, hi)
            }
            I64Sub => {
                let lo = self.scratch();
                let hi = self.hi_of(&lo);
                self.pre(format!("{lo} = {al} - {bl}"));
                self.pre(format!(
                    "{hi} = ({ah} - {bh} - ({lo} < 0) + {M32S}) % {M32S}"
                ));
                self.pre(format!("if ({lo} < 0) {lo} += {M32S}"));
                (lo, hi)
            }
            I64Mul => self.pair_call(format!("{}({al}, {ah}, {bl}, {bh})", self.rt("Mul64"))),
            I64DivS | I64DivU | I64RemS | I64RemU => {
                let unit = match op {
                    I64DivS => "DivS64",
                    I64DivU => "DivU64",
                    I64RemS => "RemS64",
                    _ => "RemU64",
                };
                self.pair_call(format!("{}({al}, {ah}, {bl}, {bh})", self.rt(unit)))
            }
            I64And | I64Or | I64Xor => {
                let half = |x: String, y: String, yc: Option<u32>| -> String {
                    match (op, yc) {
                        (I64And, Some(c)) => self.and_const(Rend::full(x), c).s,
                        (I64Or, Some(0)) | (I64Xor, Some(0)) => x,
                        _ => {
                            let unit = match op {
                                I64And => "And32",
                                I64Or => "Or32",
                                _ => "Xor32",
                            };
                            format!("{}({x}, {y})", self.rt(unit))
                        }
                    }
                };
                let (cl, ch) = match b {
                    Expr::I64Const(c) => (Some(*c as u32), Some((*c >> 32) as u32)),
                    _ => (None, None),
                };
                (half(al, bl, cl), half(ah, bh, ch))
            }
            I64Shl | I64ShrU | I64ShrS => {
                let unit = match op {
                    I64Shl => "Shl64",
                    I64ShrU => "ShrU64",
                    _ => "ShrS64",
                };
                self.pair_call(format!("{}({al}, {ah}, {bl})", self.rt(unit)))
            }
            I64Rotl | I64Rotr => {
                let unit = if op == I64Rotl { "Rotl64" } else { "Rotr64" };
                self.pair_call(format!("{}({al}, {ah}, {bl})", self.rt(unit)))
            }
            _ => unreachable!("{op:?} does not yield an i64"),
        }
    }

    /// A 64-bit shift by the constant `c`, already reduced modulo 64.
    fn shift64_const(&self, op: BinOp, al: String, ah: String, c: u32) -> (String, String) {
        use BinOp::*;
        if c == 0 {
            return (al, ah);
        }
        match op {
            I64Shl if c < 32 => {
                let al = self.atom(al);
                (
                    format!("({al} % {} * {})", pow2(32 - c), pow2(c)),
                    format!(
                        "({ah} % {} * {} + int({al} / {}))",
                        pow2(32 - c),
                        pow2(c),
                        pow2(32 - c)
                    ),
                )
            }
            I64Shl => (
                "0".to_string(),
                if c == 32 {
                    al
                } else {
                    format!("({al} % {} * {})", pow2(64 - c), pow2(c - 32))
                },
            ),
            I64ShrU if c < 32 => {
                let ah = self.atom(ah);
                (
                    format!(
                        "(int({al} / {}) + {ah} % {} * {})",
                        pow2(c),
                        pow2(c),
                        pow2(32 - c)
                    ),
                    format!("int({ah} / {})", pow2(c)),
                )
            }
            I64ShrU => (
                if c == 32 {
                    ah
                } else {
                    format!("int({ah} / {})", pow2(c - 32))
                },
                "0".to_string(),
            ),
            I64ShrS => {
                let ah = self.atom(ah);
                let sign = format!("({ah} >= 2147483648 ? 4294967295 : 0)");
                if c < 32 {
                    (
                        format!(
                            "(int({al} / {}) + {ah} % {} * {})",
                            pow2(c),
                            pow2(c),
                            pow2(32 - c)
                        ),
                        format!(
                            "({ah} >= 2147483648 ? int({ah} / {}) + {} : int({ah} / {}))",
                            pow2(c),
                            (1u64 << 32) - (1u64 << (32 - c)),
                            pow2(c)
                        ),
                    )
                } else if c == 32 {
                    (ah, sign)
                } else {
                    let k = c - 32;
                    (
                        format!(
                            "({ah} >= 2147483648 ? int({ah} / {}) + {} : int({ah} / {}))",
                            pow2(k),
                            (1u64 << 32) - (1u64 << (32 - k)),
                            pow2(k)
                        ),
                        sign,
                    )
                }
            }
            _ => unreachable!("{op:?} is not a 64-bit shift"),
        }
    }

    // -----------------------------------------------------------------
    // Conditions.

    /// An expression in boolean context: an awk condition, not the i32 0 or 1.
    fn cond(&self, e: &Expr) -> String {
        match e {
            Expr::Un(UnOp::I32Eqz, a) => self.not_cond(a),
            Expr::Un(UnOp::I64Eqz, a) => {
                let (lo, hi) = self.i64(a);
                format!("{lo} == 0 && {hi} == 0")
            }
            Expr::Bin(op, a, b) => match comparison(*op) {
                Some(rel) => self.compare(*op, rel, a, b),
                None => self.nonzero_test(e),
            },
            _ => self.nonzero_test(e),
        }
    }

    fn nonzero_test(&self, e: &Expr) -> String {
        match self.eq_rewrite(e, 0) {
            Some((x, t)) => format!("{x} != {}", int_lit(t)),
            None => format!("{} != 0", self.i32_value(e)),
        }
    }

    fn not_cond(&self, e: &Expr) -> String {
        match e {
            Expr::Un(UnOp::I32Eqz, a) => self.cond(a),
            _ if is_boolean(e) => format!("!({})", self.cond(e)),
            _ => match self.eq_rewrite(e, 0) {
                Some((x, t)) => format!("{x} == {}", int_lit(t)),
                None => format!("{} == 0", self.i32_value(e)),
            },
        }
    }

    /// The comparison `e == c` without the mask of the i32 `e`, when the shared analysis allows it.
    /// It is the rendered operand and the exact constant to compare it with.
    fn eq_rewrite(&self, e: &Expr, c: u64) -> Option<(String, i128)> {
        let (x, ctx, t) = self.el.eq_const_rewrite(e, c)?;
        if self.expr_type(x) != ValType::I32 {
            return None;
        }
        Some((self.i32e(x, ctx).s, t))
    }

    fn compare(&self, op: BinOp, (r, view): (&str, CompareOperands), a: &Expr, b: &Expr) -> String {
        match view {
            CompareOperands::IntEq if prefix_type(&format!("{op:?}")) == ValType::I64 => {
                let (al, ah) = self.i64(a);
                let (bl, bh) = self.i64(b);
                if r == "==" {
                    format!("{al} == {bl} && {ah} == {bh}")
                } else {
                    format!("({al} != {bl} || {ah} != {bh})")
                }
            }
            CompareOperands::IntEq => {
                let rewritten = match (a, b) {
                    (Expr::I32Const(c), e) | (e, Expr::I32Const(c)) => {
                        self.eq_rewrite(e, u64::from(*c))
                    }
                    _ => None,
                };
                match rewritten {
                    Some((x, t)) => format!("{x} {r} {}", int_lit(t)),
                    None => format!("{} {r} {}", self.i32_value(a), self.i32_value(b)),
                }
            }
            CompareOperands::Unsigned32 => {
                format!("{} {r} {}", self.i32_value(a), self.i32_value(b))
            }
            CompareOperands::Signed32 => {
                let flip = |x: &Expr| match x {
                    Expr::I32Const(c) => (c ^ 0x8000_0000).to_string(),
                    _ => format!("({} + 2147483648) % {M32S}", self.i32_value(x)),
                };
                format!("{} {r} {}", flip(a), flip(b))
            }
            CompareOperands::Unsigned64 | CompareOperands::Signed64 => {
                let (al, ah) = self.i64(a);
                let (bl, bh) = self.i64(b);
                let (ah, bh) = if view == CompareOperands::Signed64 {
                    let flip = |h: String| match h.parse::<u64>() {
                        Ok(c) => (c ^ 0x8000_0000).to_string(),
                        Err(_) => format!("({h} + 2147483648) % {M32S}"),
                    };
                    (flip(ah), flip(bh))
                } else {
                    (ah, bh)
                };
                let (ah, bh) = (self.atom(ah), self.atom(bh));
                let strict = &r[..1];
                format!("({ah} {strict} {bh} || {ah} == {bh} && {al} {r} {bl})")
            }
            CompareOperands::Float => {
                let ra = self.float(a);
                let rb = self.float(b);
                match r {
                    "<" | ">" => format!("{ra} {r} {rb}"),
                    _ => {
                        let (ra, rb) = (self.atom(ra), self.atom(rb));
                        let eq = float_eq(&ra, &rb);
                        match r {
                            "==" => eq,
                            "!=" => format!("!({eq})"),
                            _ => format!("({ra} {} {rb} || {eq})", &r[..1]),
                        }
                    }
                }
            }
        }
    }

    // -----------------------------------------------------------------
    // Traps.

    /// Whether evaluating `e` can trap.
    fn expr_may_trap(&self, e: &Expr) -> bool {
        expr_may_trap(e)
    }

    /// Whether running `stmts` can leave a trap pending.
    fn seq_may_trap(&self, stmts: &[Stmt]) -> bool {
        Stmt::any(stmts, &mut |s| {
            stmt_may_trap(s, &self.may_trap, &|e| self.expr_may_trap(e))
        })
    }
}

/// The count of a shift: a constant, or the awk expression of a reduced count.
enum ShiftCount {
    Const(u32),
    Var(String),
}

/// The wasm equality of two float atoms.
/// mawk compares a NaN equal to every number, so a NaN on either side is ruled out.
fn float_eq(a: &str, b: &str) -> String {
    let not_nan = |x: &str| -> Option<String> {
        let bare = x.trim_start_matches('(').trim_start_matches('-');
        match bare.trim_end_matches(')').parse::<f64>() {
            Ok(_) => None,
            Err(_) => Some(format!("!({x} == 0 && {x} == 1)")),
        }
    };
    let mut parts = vec![format!("{a} == {b}")];
    parts.extend(not_nan(a));
    parts.extend(not_nan(b));
    format!("({})", parts.join(" && "))
}

/// Whether the statement `s` itself can leave a trap pending, its nested statements aside.
fn stmt_may_trap(s: &Stmt, may_trap: &[bool], expr: &dyn Fn(&Expr) -> bool) -> bool {
    match s {
        Stmt::Store { .. }
        | Stmt::CallIndirect { .. }
        | Stmt::MemoryCopy { .. }
        | Stmt::MemoryFill { .. }
        | Stmt::MemoryInit { .. }
        | Stmt::TableInit { .. }
        | Stmt::TableCopy { .. }
        | Stmt::Unreachable => true,
        Stmt::Call { func, args, .. } => may_trap[*func as usize] || args.iter().any(expr),
        Stmt::Assign { expr: e, .. }
        | Stmt::LocalSet { expr: e, .. }
        | Stmt::GlobalSet { expr: e, .. }
        | Stmt::MemoryGrow { delta: e, .. }
        | Stmt::If { cond: e, .. }
        | Stmt::BrIf { cond: e, .. }
        | Stmt::BrTable { index: e, .. } => expr(e),
        Stmt::Return { values } | Stmt::Br(BrTarget::Return { values }) => values.iter().any(expr),
        Stmt::ReturnCall { .. }
        | Stmt::ReturnCallIndirect { .. }
        | Stmt::Throw { .. }
        | Stmt::ThrowRef { .. } => true,
        Stmt::SourceLine(_)
        | Stmt::Block { .. }
        | Stmt::Loop { .. }
        | Stmt::TryTable { .. }
        | Stmt::Br(_)
        | Stmt::DataDrop { .. }
        | Stmt::ElemDrop { .. } => false,
    }
}

/// Which functions can return with a trap pending, and which can recurse.
/// A `call_indirect` can reach every function of its type that an element segment holds.
/// A function that recurses counts its depth, so it can trap with "call stack exhausted".
fn call_analysis(module: &Module, funcs: &[Func]) -> (Vec<bool>, Vec<bool>) {
    let nimp = module.imported_funcs.len();
    let total = nimp + funcs.len();
    let in_tables: BTreeSet<u32> = module
        .elems
        .iter()
        .flat_map(|e| e.items.iter())
        .filter_map(|i| match i {
            ElemItem::Func(f) => Some(*f),
            _ => None,
        })
        .collect();
    let key_of = |f: u32| type_key(module.func_type(f), dewasm_backend::val_name);
    let mut by_key: BTreeMap<String, Vec<u32>> = BTreeMap::new();
    for f in &in_tables {
        by_key.entry(key_of(*f)).or_default().push(*f);
    }
    let mut edges: Vec<Vec<u32>> = vec![Vec::new(); total];
    let mut local_traps = vec![true; total];
    for (i, func) in funcs.iter().enumerate() {
        let idx = nimp + i;
        let mut out = BTreeSet::new();
        Stmt::any(&func.body, &mut |s| {
            match s {
                Stmt::Call { func, .. } => {
                    out.insert(*func);
                }
                Stmt::CallIndirect { type_idx, .. } => {
                    let key = type_key(&module.types[*type_idx as usize], dewasm_backend::val_name);
                    out.extend(by_key.get(&key).into_iter().flatten().copied());
                }
                _ => {}
            }
            false
        });
        edges[idx] = out.into_iter().collect();
        let none = vec![false; total];
        let gen_free = expr_may_trap;
        local_traps[idx] = Stmt::any(&func.body, &mut |s| {
            !matches!(s, Stmt::Call { .. }) && stmt_may_trap(s, &none, &gen_free)
                || matches!(s, Stmt::Call { args, .. } if args.iter().any(gen_free))
        });
    }
    let deep = recursive(&edges);
    let mut may_trap: Vec<bool> = (0..total)
        .map(|f| f < nimp || local_traps[f] || deep[f])
        .collect();
    loop {
        let mut changed = false;
        for f in nimp..total {
            if !may_trap[f] && edges[f].iter().any(|g| may_trap[*g as usize]) {
                may_trap[f] = true;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    (may_trap, deep)
}

/// Whether evaluating `e` can trap: a load, a division, or a conversion to an integer.
fn expr_may_trap(e: &Expr) -> bool {
    use BinOp::*;
    match e {
        Expr::Load { .. } => true,
        Expr::Bin(op, a, b) => {
            let divides = match op {
                I32DivU | I32RemU | I64DivU | I64RemU | I32RemS | I64RemS => {
                    !matches!(**b, Expr::I32Const(c) if c != 0)
                        && !matches!(**b, Expr::I64Const(c) if c != 0)
                }
                I32DivS => !matches!(**b, Expr::I32Const(c) if c != 0 && c != u32::MAX),
                I64DivS => !matches!(**b, Expr::I64Const(c) if c != 0 && c != u64::MAX),
                _ => false,
            };
            divides || expr_may_trap(a) || expr_may_trap(b)
        }
        Expr::Un(op, a) => {
            use UnOp::*;
            matches!(
                op,
                I32TruncF32S
                    | I32TruncF32U
                    | I32TruncF64S
                    | I32TruncF64U
                    | I64TruncF32S
                    | I64TruncF32U
                    | I64TruncF64S
                    | I64TruncF64U
            ) || expr_may_trap(a)
        }
        Expr::Select { cond, then, els } => {
            expr_may_trap(cond) || expr_may_trap(then) || expr_may_trap(els)
        }
        _ => false,
    }
}

/// Which nodes of the graph `edges` lie on a cycle, by Tarjan's algorithm without recursion.
fn recursive(edges: &[Vec<u32>]) -> Vec<bool> {
    let n = edges.len();
    let mut index = vec![usize::MAX; n];
    let mut low = vec![0; n];
    let mut on_stack = vec![false; n];
    let mut stack = Vec::new();
    let mut out = vec![false; n];
    let mut next = 0;
    for root in 0..n {
        if index[root] != usize::MAX {
            continue;
        }
        let mut work: Vec<(usize, usize)> = vec![(root, 0)];
        index[root] = next;
        low[root] = next;
        next += 1;
        stack.push(root);
        on_stack[root] = true;
        while let Some(&(v, k)) = work.last() {
            if let Some(&w) = edges[v].get(k) {
                let top = work.len() - 1;
                work[top].1 += 1;
                let w = w as usize;
                if index[w] == usize::MAX {
                    index[w] = next;
                    low[w] = next;
                    next += 1;
                    stack.push(w);
                    on_stack[w] = true;
                    work.push((w, 0));
                } else if on_stack[w] {
                    low[v] = low[v].min(index[w]);
                }
                continue;
            }
            work.pop();
            if let Some(&(u, _)) = work.last() {
                low[u] = low[u].min(low[v]);
            }
            if low[v] == index[v] {
                let mut members = Vec::new();
                loop {
                    let w = stack.pop().expect("on the stack");
                    on_stack[w] = false;
                    members.push(w);
                    if w == v {
                        break;
                    }
                }
                let cyclic = members.len() > 1 || edges[v].contains(&(v as u32));
                for m in members {
                    out[m] = cyclic;
                }
            }
        }
    }
    out
}

/// The thresholds of [`licm`].
/// A hoisted load saves an array read and a bounds check, and a guard costs two compares.
/// So one hoisted load is already worth the guards.
const LICM_PARAMS: licm::Params = licm::Params {
    min_hoisted_with_stores: 1,
};

/// The functions as emitted: byte-scatter loops fused, then invariant loads hoisted.
/// Loop bodies are not extracted, since a call costs awk more than a loop iteration does.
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

/// The items of one call that fills a data or element array.
/// The most items of one string literal of data: 512 words of 10 digits and a comma.
/// mawk reads no string literal of 8192 bytes or more.
const DATA_CHUNK: usize = 512;

fn byte_list(data: &[u8]) -> String {
    data.iter().map(u8::to_string).collect::<Vec<_>>().join(",")
}

pub use dewasm_backend::WASI_PREVIEW1_FUNCTIONS;

#[cfg(test)]
mod units {
    use super::*;

    #[test]
    fn all_units_bundle() {
        let bundle =
            runtime(&bundler().units().map(|u| u.id.clone()).collect(), "m").expect("bundle");
        assert!(bundle.contains("function m__Trap("));
        assert!(!bundle.contains("Rt_"));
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
    fn prefixes_apply_at_the_start_of_a_name() {
        assert_eq!(
            prefixed("Rt_Trap(x) + Api_capture + XRt_Y", "m"),
            "m__Trap(x) + m_capture + XRt_Y"
        );
    }

    #[test]
    fn mentions_matches_whole_names() {
        assert!(mentions("(l0 + 1)", "l0"));
        assert!(!mentions("(l0h + 1)", "l0"));
        assert!(!mentions("(xl0 + 1)", "l0"));
    }
}
