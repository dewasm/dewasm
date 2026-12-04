//! jq backend: translates dewasm IR into one jq module with its runtime inside.
//!
//! Lowering conventions:
//! - jq values cannot change, so every function takes and returns the whole state: the world.
//!   The world is an array; `.[0]` is the pending branch, `.[1]` the arguments and results.
//!   A memory, a global, a table, and a segment each own one slot of it.
//!   jq writes an array in place while it holds the only reference to it.
//!   So no generated code binds a memory or the world to a variable.
//! - An i32 is a masked-unsigned number in `[0, 2^32)`, every result masked.
//!   A double holds every value of that range exactly, and every product below 2^53.
//!   An i64 is the pair `[HIGH, LOW]` of two such numbers.
//!   jq has no bitwise operator, so `and`, `or`, and `xor` read a byte table in `.[6]`.
//! - f32/f64 are jq numbers, which are doubles; an f32 result is re-rounded by `rt_f32`.
//!   jq cannot read the payload or the sign of a NaN, so every NaN is the positive quiet one.
//! - A local is a `$` binding, bound again at each assignment.
//!   A binding ends with its parentheses, so a value that leaves a construct is spilled to `.[2]`.
//! - jq has no jump: a branch sets `.[0]`, and the statements after it run under `.[0] == 0`.
//!   A loop is a recursive definition without parameters, which jq calls as a tail call.
//! - A jq definition sees only the definitions before it.
//!   Functions come callees first; any other call re-enters the instance's dispatcher `run`.
//!
//! The runtime is composed from per-function units under `units/`, named with the prefix `rt_`.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::sync::OnceLock;

use anyhow::Result;
use dewasm_backend::masking::{shift_count_mode, ShiftCountMode};
use dewasm_backend::{
    check_module_support, comparison, fuse, is_wasi_module, licm, module_name_error, type_key,
    wasi_bundled, Backend, CompareOperands, GenOptions, Mode, OutputFile, RuntimeBundler,
    RuntimeLinkage, RuntimeScope, SupportStatus,
};
use dewasm_core::feature::Feature;
use dewasm_core::ir::{
    BinOp, BrTarget, ElemItem, ElemKind, ExportKind, Expr, Func, LoadOp, Module, Stmt, StoreOp,
    Temp, UnOp, ValType,
};

include!(concat!(env!("OUT_DIR"), "/units.rs"));

/// The runtime unit bundler for jq (see `crates/dewasm-backend-jq/units/`).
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

/// The runtime for the closure of `seeds`.
/// A jq definition sees only the definitions before it, so each unit follows the units it requires.
pub fn runtime(seeds: &BTreeSet<String>) -> Result<String> {
    let b = bundler();
    let closure = b.closure(seeds)?;
    let units: BTreeMap<&'static str, &'static dewasm_backend::RuntimeUnit> =
        b.units().map(|u| (u.id.as_str(), u)).collect();
    let mut done = BTreeSet::new();
    let mut out = String::new();
    fn visit<'u>(
        id: &'u str,
        units: &BTreeMap<&'u str, &'u dewasm_backend::RuntimeUnit>,
        done: &mut BTreeSet<&'u str>,
        out: &mut String,
    ) {
        if !done.insert(id) {
            return;
        }
        let unit = units[id];
        if let Some(scope) = id.split('/').next() {
            let prelude = format!("{scope}/_prelude");
            if let Some((key, _)) = units.get_key_value(prelude.as_str()) {
                visit(key, units, done, out);
            }
        }
        for dep in &unit.requires {
            let (key, _) = units.get_key_value(dep.as_str()).expect("known unit");
            visit(key, units, done, out);
        }
        out.push_str(&unit.body);
        out.push('\n');
    }
    for id in &closure {
        let (key, _) = units.get_key_value(id.as_str()).expect("known unit");
        visit(key, &units, &mut done, &mut out);
    }
    Ok(out)
}

/// The options every run of a standalone program passes to jq before `-f FILE`.
/// `-n` runs the program once, and `-R -s` makes `input` the whole standard input as one string.
/// `-j` writes the output strings as they are, with no newline after each.
pub const JQ_ARGS: [&str; 4] = ["-n", "-R", "-s", "-j"];

/// Locate a `jq` (1.8 or later) able to run generated programs.
/// Honors `$DEWASM_JQ`, then `jq`.
/// A missing interpreter is a loud failure at the call site, not here.
pub fn find_jq() -> Option<std::path::PathBuf> {
    static JQ: OnceLock<Option<std::path::PathBuf>> = OnceLock::new();
    JQ.get_or_init(find_jq_uncached).clone()
}

fn find_jq_uncached() -> Option<std::path::PathBuf> {
    use std::path::PathBuf;
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(env) = std::env::var("DEWASM_JQ") {
        candidates.push(PathBuf::from(env));
    }
    candidates.push(PathBuf::from("jq"));
    for candidate in candidates {
        let Ok(out) = std::process::Command::new(&candidate)
            .arg("--version")
            .stdin(std::process::Stdio::null())
            .output()
        else {
            continue;
        };
        let version = String::from_utf8_lossy(&out.stdout);
        let Some(rest) = version.trim().strip_prefix("jq-") else {
            continue;
        };
        let mut parts = rest.split(['.', '-']);
        let major: u32 = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
        let minor: u32 = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
        if (major, minor) >= (1, 8) {
            return Some(candidate);
        }
    }
    None
}

pub struct JqBackend;

impl Backend for JqBackend {
    fn name(&self) -> &str {
        "jq"
    }

    fn file_extension(&self) -> &str {
        "jq"
    }

    fn has_wasi_p1(&self, name: &str) -> bool {
        name.starts_with(|c: char| c.is_ascii_lowercase())
            && bundler().has_unit(&format!("wasi/{name}"))
    }

    fn feature_status(&self, feature: Feature) -> SupportStatus {
        match feature {
            // jq numbers are IEEE doubles; f32 re-rounds through `rt_f32`.
            Feature::Floats => SupportStatus::Supported,
            // An imported memory, global, or table is the exporter's slot of the world.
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
            anyhow::bail!("the jq backend embeds its runtime in each module; it has no shared one");
        }
        let wasi = wasi_bundled(module, opts.default_wasi, bundler());
        let name = match opts.mode {
            Mode::Library => opts.module_name.clone(),
            Mode::Standalone => STANDALONE_NAME.to_string(),
        };
        let mut extra = BTreeSet::new();
        if opts.mode == Mode::Standalone {
            extra.insert("rt/utf8decode".to_string());
            extra.insert("rt/utf8encode".to_string());
        }
        let mut out = generate_inner(
            module,
            &name,
            opts.default_wasi,
            &extra,
            opts.function_names,
        )?;
        if opts.mode == Mode::Standalone {
            out.push('\n');
            out.push_str(&standalone_main(wasi));
        }
        Ok(vec![OutputFile {
            name: format!("{}.jq", opts.module_name),
            contents: out.into_bytes(),
        }])
    }
}

/// The instance name of a standalone program, which is also the guest's `argv[0]`.
/// jq tells a program neither its file name nor its command line.
pub const STANDALONE_NAME: &str = "main";

/// The program around a standalone module, run as `jq -nRsj -f FILE --args -- ARGS...`.
/// A leading run of `--dir` and `--env` flags sets up WASI; the rest is the guest's `argv[1..]`.
/// No directory can be preopened, so `--dir` flags are read and dropped.
/// An `--env` name given twice keeps its first position and its last value, as Wasmtime does.
/// jq writes a program's output only when the program ends, so standard output is kept until then.
/// It exits with the guest's `proc_exit` code, 134 on a trap, and 0 otherwise.
fn standalone_main(wasi: bool) -> String {
    let set_wasi = if wasi {
        "setpath([3, \"args\"]; [\"main.jq\"] + $args)\n| setpath([3, \"env\"]; $env)\n| "
    } else {
        ""
    };
    format!(
        r#"def usage($flag):
  (if $flag == "--env" then "NAME[=VAL]" else "HOST::GUEST" end) as $want
  | "\($flag) requires a \($want) argument\n" | halt_error(1);

def parse_flags:
  def go:
    .args as $a
    | if ($a | length) == 0 then .
      elif $a[0] == "--" then .args = $a[1:]
      else
        (if $a[0] == "--dir" or ($a[0] | startswith("--dir=")) then "--dir"
         elif $a[0] == "--env" or ($a[0] | startswith("--env=")) then "--env"
         else "" end) as $flag
        | if $flag == "" then .
          else
            (if $a[0] == $flag then
               (if ($a | length) < 2 then usage($flag) else . end) | [$a[1], $a[2:]]
             else [$a[0][6:], $a[1:]] end) as [$spec, $rest]
            | .args = $rest
            | if $flag == "--env" then
                ($spec | split("=")[0]) as $key
                | (if $spec | contains("=") then $spec
                   elif $ENV | has($key) then "\($key)=\($ENV[$key])"
                   else null end) as $entry
                | if $entry == null then .
                  elif .env | has($key) then .env[$key] = $entry
                  else .keys += [$key] | .env[$key] = $entry end
              else . end
            | go
          end
      end;
  {{"args": ., "keys": [], "env": {{}}}} | go;

# The output the guest wrote, then its exit; `halt_error` with "" writes nothing more.
def finish:
  ([(.world[3].out // [])[][]] | rt_utf8decode),
  (.code as $code
   | if .msg != null then "\(.msg)\n" | halt_error($code)
     elif $code != 0 then "" | halt_error($code)
     else empty end);

$ARGS.positional | parse_flags | .args as $args | ([.keys[] as $k | .env[$k]]) as $env
| world
| {set_wasi}(try (instantiate(setpath([1]; null)) | .[1] as $h | setpath([1]; [])
       | invoke($h; "_start"; setpath([1]; null)) | {{"code": 0, "world": .}})
  catch (
    if type != "object" then error
    elif .wasm == "exit" then {{"code": .code, "world": .world}}
    elif .wasm == "trap" then {{"code": 134, "world": .world, "msg": "trap: \(.msg)"}}
    elif .wasm == "link" then {{"code": 1, "world": .world, "msg": .msg}}
    else error end))
| finish
"#
    )
}

/// The library-mode module name is the file's name without `.jq`, used unchanged.
/// `import "NAME" as NAME;` binds the module under that name, so it is an identifier.
fn check_module_name(name: &str) -> Result<()> {
    let ok = name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    if ok {
        Ok(())
    } else {
        Err(module_name_error(
            "jq",
            name,
            "an identifier: [A-Za-z_] then [A-Za-z0-9_] (e.g. add, sqlite3_shell)",
        ))
    }
}

/// A jq string literal.
/// `\` is escaped, so no `\(` interpolation can appear.
pub fn jq_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c if (c as u32) < 0x20 || c == '\u{7f}' => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// A jq string whose code points are the bytes of `data`, for `explode`.
/// A byte from 0x80 is the character of that code point, two bytes of UTF-8 in the program.
/// jq parses a string literal much faster than an array literal of the same numbers.
fn byte_string(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len() + 2);
    out.push('"');
    for &b in data {
        match b {
            b'"' => out.push_str("\\\""),
            b'\\' => out.push_str("\\\\"),
            0x20..=0x7e => out.push(b as char),
            0x80..=0xff => out.push(char::from(b)),
            b => {
                let _ = write!(out, "\\u{:04x}", b);
            }
        }
    }
    out.push('"');
    out
}

/// The module as one jq module: its runtime, its instance function, and its API.
/// `name` is the instance's code name, which a glue's `call` dispatch compares.
/// `extra_seeds` are runtime units included whether or not the module uses them.
pub fn generate_inner(
    module: &Module,
    name: &str,
    default_wasi: bool,
    extra_seeds: &BTreeSet<String>,
    function_names: bool,
) -> Result<String> {
    check_module_support(&JqBackend, module)?;
    let funcs = transformed_funcs(module);
    let gen = Gen::new(
        module,
        &funcs,
        name,
        default_wasi,
        function_names,
        extra_seeds,
    );
    let body = place_markers(&gen.module_body());
    let uses = gen.uses.into_inner();
    let mut out = String::from("# Generated by dewasm. Do not edit.\n\n");
    out.push_str(&runtime(&uses)?);
    out.push('\n');
    out.push_str(&body);
    Ok(out)
}

const M32: &str = "4294967296";

/// Brackets a `--dwarf-line` marker in the generated text until `place_markers` moves it.
/// No string literal holds it raw: `jq_string` and `byte_string` escape it.
const MARK: char = '\u{1}';

/// Move each marker to a comment line of its own, before the line it was written in.
/// A jq comment runs to the end of its line, so a marker cannot stay inside code.
/// The code lines are then the same with or without markers.
fn place_markers(text: &str) -> String {
    if !text.contains(MARK) {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        let mut parts = line.split(MARK);
        let mut code = String::from(parts.next().unwrap_or(""));
        while let Some(marker) = parts.next() {
            let _ = writeln!(out, "# {marker}");
            code.push_str(parts.next().unwrap_or(""));
        }
        out.push_str(&code);
    }
    out
}

/// The stack size past which a call traps as stack exhaustion, in units of a small frame.
/// jq keeps its frames on the heap, so only this count limits the recursion.
/// A small frame takes about 150 bytes, and each variable adds 16: see `frame_size`.
/// So the frames of the deepest recursion take tens of megabytes.
const MAX_DEPTH: u32 = 100_000;

/// The size of a frame with `vars` variables, in units of a small frame.
fn frame_size(vars: usize) -> u32 {
    1 + (vars / 10) as u32
}

/// A memory grows to at most this many pages.
/// jq holds a page as 16384 numbers of 16 bytes each, 256 KiB.
/// So this limit, 256 MiB of wasm memory, takes 1 GiB of host memory.
const MAX_PAGES: u64 = 4096;

/// The functions of one jq definition level of the instance.
/// jq refuses a definition with more than 4095 local definitions.
/// The bytes of code after which a statement sequence continues in a definition of its own.
/// jq refuses a definition that compiles to more than 65535 bytes of bytecode.
/// Its parser also refuses a chain nested about 10000 levels deep, and a binding is 4 of them.
const CUT_WEIGHT: usize = 16_000;

/// The open constructs past which a large statement sequence moves to a definition of its own.
const CUT_NESTING: usize = 16;

/// The statements, nested ones included, that make a sequence large for `CUT_NESTING`.
const CUT_NESTING_STMTS: usize = 64;

/// The functions one dispatch definition searches.
const DISPATCH_GROUP: usize = 64;

const FUNCS_PER_LEVEL: usize = 2000;

/// The world slot of the arguments of a runtime helper that writes the world.
const ARG_SLOT: u32 = 7;

/// A variable of a function: a local or a temp.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Var {
    Local(u32),
    Temp(Temp),
}

fn temp_name(t: Temp) -> String {
    let kind = match t.ty {
        ValType::I32 => "i",
        ValType::I64 => "j",
        ValType::F32 => "f",
        ValType::F64 => "d",
        _ => "r",
    };
    format!("$t{}{kind}", t.depth)
}

fn var_name(v: Var) -> String {
    match v {
        Var::Local(i) => format!("$l{i}"),
        Var::Temp(t) => temp_name(t),
    }
}

fn zero(ty: ValType) -> &'static str {
    match ty {
        ValType::I64 => "[0, 0]",
        ValType::I32 | ValType::F32 | ValType::F64 => "0",
        _ => "null",
    }
}

/// A jq number literal for a double.
/// A literal keeps its decimal text, and two literals compare as decimals.
/// The shortest text that reads back as the double is unique to it, so they compare as doubles do.
/// jq reads `-0` as 0, so the negative zero is a product.
fn f64_literal(bits: u64) -> String {
    let v = f64::from_bits(bits);
    if v.is_nan() {
        return "nan".to_string();
    }
    if v.is_infinite() {
        return if v < 0.0 { "(-infinite)" } else { "infinite" }.to_string();
    }
    if v == 0.0 {
        return if v.is_sign_negative() {
            "(0 * -1)"
        } else {
            "0"
        }
        .to_string();
    }
    let s = format!("{v:e}");
    if s.starts_with('-') {
        format!("({s})")
    } else {
        s
    }
}

fn f32_literal(bits: u32) -> String {
    f64_literal(f64::from(f32::from_bits(bits)).to_bits())
}

fn i64_literal(v: u64) -> String {
    format!("[{}, {}]", v >> 32, v & 0xffff_ffff)
}

/// The labels whose end the statement being emitted reaches with no statement in between.
#[derive(Clone, Default)]
struct Tail {
    /// A branch to one of these is a fall-through.
    labels: Vec<u32>,
    /// The loop a branch to which may call the loop's definition as a tail call.
    /// That holds when nothing at all, not even a reload, follows on the way to its body's end.
    loop_head: Option<u32>,
    /// Whether a `return` here needs no pending branch: the function ends next.
    func_end: bool,
}

/// The emitted text of a statement sequence.
/// A guard or a branch's `else` stays open until its group closes: `closers` holds their ends.
#[derive(Default)]
struct Out {
    buf: String,
    closers: Vec<&'static str>,
}

impl Out {
    fn piece(&mut self, s: &str) {
        self.buf.push_str(s);
        self.buf.push_str(" |\n");
    }

    /// End the chain: `.` passes the world on, then the open guards close.
    fn close(mut self) -> String {
        self.buf.push('.');
        while let Some(c) = self.closers.pop() {
            self.buf.push_str(c);
        }
        self.buf
    }
}

/// What a sequence left behind for the code after it.
#[derive(Default)]
struct SeqResult {
    /// No path reaches the end of the sequence with no branch pending.
    dead: bool,
    /// The labels a branch in the sequence left pending, and -1 for a pending return.
    pending: BTreeSet<i64>,
}

struct Gen<'a> {
    module: &'a Module,
    funcs: &'a [Func],
    name: String,
    default_wasi: bool,
    function_names: bool,
    uses: RefCell<BTreeSet<String>>,
    /// The position of each function index in emission order; imports come first.
    position: Vec<usize>,
    /// Whether some `and`, `or`, or `xor` reads the byte table.
    uses_and: Cell<bool>,
    // The state of the function being emitted.
    vars: RefCell<BTreeMap<Var, usize>>,
    total_reads: RefCell<Vec<u32>>,
    real_brs: RefCell<BTreeSet<u32>>,
    ret_reset: Cell<bool>,
    fresh: Cell<u32>,
    current: Cell<u32>,
    /// The variables a branch to each block or `if` label around the code spills.
    label_escaping: RefCell<BTreeMap<u32, Vec<Var>>>,
    /// The variables a branch to each loop label around the code spills.
    loop_carried: RefCell<BTreeMap<u32, Vec<Var>>>,
    /// The variables the outermost loop around the code reads, if any.
    loop_reads: RefCell<Option<BTreeSet<Var>>>,
    /// The bytes of code the definition being emitted holds so far.
    weight: Cell<usize>,
    /// The bytes of the `--dwarf-line` markers written so far, which `weight` leaves out.
    marker_bytes: Cell<usize>,
    /// The frame size of the function being emitted.
    frame: Cell<u32>,
    /// The blocks, loops, and `if`s open in the definition being emitted.
    nesting: Cell<usize>,
    /// The definitions of the cut-off rests of the function being emitted, in definition order.
    rests: RefCell<Vec<String>>,
}

impl<'a> Gen<'a> {
    fn new(
        module: &'a Module,
        funcs: &'a [Func],
        name: &str,
        default_wasi: bool,
        function_names: bool,
        extra: &BTreeSet<String>,
    ) -> Self {
        let order = function_order(module, funcs);
        let mut position = vec![0; module.imported_funcs.len() + funcs.len()];
        for (pos, idx) in order.iter().enumerate() {
            position[*idx as usize] = pos;
        }
        Gen {
            module,
            funcs,
            name: name.to_string(),
            default_wasi,
            function_names,
            uses: RefCell::new(extra.clone()),
            position,
            uses_and: Cell::new(false),
            vars: RefCell::new(BTreeMap::new()),
            total_reads: RefCell::new(Vec::new()),
            real_brs: RefCell::new(BTreeSet::new()),
            ret_reset: Cell::new(false),
            fresh: Cell::new(0),
            current: Cell::new(0),
            label_escaping: RefCell::new(BTreeMap::new()),
            loop_carried: RefCell::new(BTreeMap::new()),
            loop_reads: RefCell::new(None),
            weight: Cell::new(0),
            marker_bytes: Cell::new(0),
            frame: Cell::new(1),
            nesting: Cell::new(0),
            rests: RefCell::new(Vec::new()),
        }
    }

    fn use_unit(&self, id: &str) {
        self.uses.borrow_mut().insert(id.to_string());
    }

    /// Reference the runtime definition of unit `rt/<name>`.
    fn rt(&self, name: &str) -> String {
        self.use_unit(&format!("rt/{name}"));
        format!("rt_{name}")
    }

    fn fresh(&self) -> String {
        let n = self.fresh.get();
        self.fresh.set(n + 1);
        format!("$e{n}")
    }

    fn func_name(&self, idx: u32) -> String {
        let suffix = if (idx as usize) < self.module.imported_funcs.len() {
            String::new()
        } else {
            dewasm_backend::function_name_suffix(self.module, idx, self.function_names)
        };
        format!("F{idx}{suffix}")
    }

    fn type_key_of(&self, func_idx: u32) -> String {
        jq_string(&type_key(
            self.module.func_type(func_idx),
            dewasm_backend::val_name,
        ))
    }

    fn nglobals(&self) -> usize {
        self.module.imported_globals.len() + self.module.globals.len()
    }

    fn ntables(&self) -> usize {
        self.module.imported_tables.len() + self.module.tables.len()
    }

    /// The names bound to the slots of an instance, in the order of its `slots` array.
    fn slot_names(&self) -> Vec<String> {
        let m = self.module;
        let mut names = vec!["$M".to_string()];
        names.extend((0..self.nglobals()).map(|i| format!("$g{i}")));
        names.extend((0..self.ntables()).map(|i| format!("$T{i}")));
        names.extend((0..m.datas.len()).map(|i| format!("$D{i}")));
        names.extend((0..m.elems.len()).map(|i| format!("$E{i}")));
        names
    }

    fn module_body(&self) -> String {
        let m = self.module;
        let nimp = m.imported_funcs.len();
        let mut order: Vec<u32> = (0..(nimp + self.funcs.len()) as u32).collect();
        order.sort_by_key(|i| self.position[*i as usize]);

        let mut defs: Vec<String> = Vec::new();
        for &idx in &order {
            if (idx as usize) < nimp {
                defs.push(self.import_stub(idx));
            } else {
                let func = &self.funcs[idx as usize - nimp];
                defs.push(self.function(idx, func));
            }
        }
        let init = self.init();
        let dispatch = self.dispatch(&order);

        let mut out = String::new();
        out.push_str(
            "# The instance: IMPORTS answers the requests in `.[4]` (see the API below).\n",
        );
        out.push_str("def instance(imports):\n");
        out.push_str("def run:\n");
        let _ = writeln!(
            out,
            ".[4] as [$I, $f] | .[$I] as {{\"slots\": [{}], \"imp\": $IMP}} |",
            self.slot_names().join(", ")
        );
        let mut levels = 0;
        for (i, def) in defs.iter().enumerate() {
            if i > 0 && i % FUNCS_PER_LEVEL == 0 {
                // A new level of definitions: jq refuses more than 4095 in one.
                let _ = writeln!(out, "def level{levels}:");
                levels += 1;
            }
            out.push_str(def);
        }
        out.push_str(&init);
        let _ = writeln!(out, "if $f < 0 then init else\n{dispatch}\nend");
        for l in (0..levels).rev() {
            let _ = writeln!(out, ";\nlevel{l}");
        }
        out.push_str(";\nrun;\n\n");
        out.push_str(&self.api());
        out
    }

    /// The dispatch over the function index `$f`: a binary search down to one call.
    /// Each run of `DISPATCH_GROUP` functions searches in a definition of its own.
    /// jq refuses a definition whose code is too long, and one search over every function is.
    fn dispatch(&self, order: &[u32]) -> String {
        fn tree(idx: &[u32], leaf: &dyn Fn(usize) -> String, base: usize) -> String {
            match idx {
                [] => "rt_linkerr(\"no function\")".to_string(),
                [_] => leaf(base),
                _ => {
                    let mid = idx.len() / 2;
                    format!(
                        "if $f < {} then {} else {} end",
                        idx[mid],
                        tree(&idx[..mid], leaf, base),
                        tree(&idx[mid..], leaf, base + mid)
                    )
                }
            }
        }
        let mut idx: Vec<u32> = order.to_vec();
        idx.sort();
        self.use_unit("rt/linkerr");
        let mut out = String::new();
        let groups: Vec<&[u32]> = idx.chunks(DISPATCH_GROUP).collect();
        for (k, group) in groups.iter().enumerate() {
            let leaf = |i: usize| self.func_name(group[i]);
            let _ = writeln!(out, "def d{k}: {};", tree(group, &leaf, 0));
        }
        let firsts: Vec<u32> = groups.iter().map(|g| g[0]).collect();
        let leaf = |k: usize| format!("d{k}");
        out.push_str(&tree(&firsts, &leaf, 0));
        out
    }

    /// The definition of imported function `idx`.
    /// A WASI function the glue does not provide runs the bundled unit, or answers ENOSYS.
    fn import_stub(&self, idx: u32) -> String {
        let imp = &self.module.imported_funcs[idx as usize];
        let nres = self.module.func_type(idx).results.len();
        let normalize = match nres {
            1 => " | setpath([1]; .[1][0])",
            _ => "",
        };
        let glue = format!(
            "setpath([1]; .[1][1:]) | setpath([4]; {{\"op\": \"call\", \"ref\": $IMP[{idx}]}}) \
             | imports{normalize}"
        );
        let bundled = if is_wasi_module(&imp.module) && self.default_wasi {
            let unit = format!("wasi/{}", imp.name);
            if bundler().has_unit(&unit) {
                self.use_unit(&unit);
                Some(format!("setpath([1]; [$M] + .[1][1:]) | wasi_{}", imp.name))
            } else {
                Some("setpath([1]; 52)".to_string())
            }
        } else {
            None
        };
        match bundled {
            Some(b) => format!(
                "def {}: if $IMP[{idx}] == 1 then {b} else {glue} end;\n",
                self.func_name(idx)
            ),
            None => format!("def {}: {glue};\n", self.func_name(idx)),
        }
    }

    /// The `init` operation: the active segments, then the start function.
    fn init(&self) -> String {
        let m = self.module;
        let mut w = Out::default();
        self.current.set(u32::MAX);
        for (i, elem) in m.elems.iter().enumerate() {
            match &elem.kind {
                ElemKind::Active {
                    table_index,
                    offset,
                } => {
                    w.piece(&format!(
                        "setpath([{ARG_SLOT}]; [$T{table_index}, $E{i}, {}, 0, {}]) | {}",
                        self.expr(offset),
                        elem.items.len(),
                        self.rt("tableinit")
                    ));
                    w.piece(&format!("setpath([$E{i}]; [])"));
                }
                ElemKind::Declared => w.piece(&format!("setpath([$E{i}]; [])")),
                ElemKind::Passive => {}
            }
        }
        for (i, data) in m.datas.iter().enumerate() {
            if let Some(offset) = &data.offset {
                w.piece(&format!(
                    "setpath([{ARG_SLOT}]; [$M, $D{i}, {}, 0, {}]) | {}",
                    self.expr(offset),
                    data.data.len(),
                    self.rt("meminit")
                ));
                w.piece(&format!("setpath([$D{i}]; [])"));
            }
        }
        if let Some(start) = m.start {
            w.piece(&format!("setpath([1]; [0]) | {}", self.call_target(start)));
        }
        format!("def init: {};\n", w.close())
    }

    /// The module's API, which a glue program calls.
    fn api(&self) -> String {
        let m = self.module;
        let mut out = String::new();
        out.push_str(&self.instantiate());

        // The result count of each function, to turn its result into an array.
        let nres: Vec<String> = (0..(m.imported_funcs.len() + self.funcs.len()) as u32)
            .map(|i| m.func_type(i).results.len().to_string())
            .collect();
        let _ = writeln!(
            out,
            "\n# Call the function `.[4].ref` = [HANDLE, INDEX] of an instance of this module.\n\
             # `.[1]` holds the arguments, and then the array of results.\n\
             def call(imports):\n  \
             .[4].ref as [$h, $f]\n  \
             | setpath([1]; [0] + .[1]) | setpath([4]; [$h, $f]) | instance(imports)\n  \
             | [{}][$f] as $n\n  \
             | if $n == 1 then setpath([1]; [.[1]]) elif $n == 0 then setpath([1]; []) else . end;",
            nres.join(", ")
        );

        // Every export by name.
        let slots = self.slot_names();
        let pos = |name: &str| slots.iter().position(|s| s == name).unwrap();
        let mut entries = Vec::new();
        for export in &m.exports {
            let value = match export.kind {
                ExportKind::Func(f) => format!(
                    "{{\"kind\": \"func\", \"type\": {}, \"ref\": [$h, {f}]}}",
                    self.type_key_of(f)
                ),
                ExportKind::Memory => format!(
                    "{{\"kind\": \"memory\", \"slot\": .[$h].slots[{}]}}",
                    pos("$M")
                ),
                ExportKind::Global(g) => {
                    let (ty, mutable) = match m.imported_globals.get(g as usize) {
                        Some(ig) => (ig.ty, ig.mutable),
                        None => {
                            let gl = &m.globals[g as usize - m.imported_globals.len()];
                            (gl.ty, gl.mutable)
                        }
                    };
                    format!(
                        "{{\"kind\": \"global\", \"slot\": .[$h].slots[{}], \"type\": \"{}\", \"mut\": {mutable}}}",
                        pos(&format!("$g{g}")),
                        dewasm_backend::val_name(ty)
                    )
                }
                ExportKind::Table(t) => format!(
                    "{{\"kind\": \"table\", \"slot\": .[$h].slots[{}]}}",
                    pos(&format!("$T{t}"))
                ),
                // Exception handling is declared unsupported, so no tag reaches here.
                ExportKind::Tag(_) => "null".to_string(),
            };
            entries.push(format!(
                "if $name == {} then {value}",
                jq_string(&export.name)
            ));
        }
        let lookup = if entries.is_empty() {
            "null".to_string()
        } else {
            format!("{} else null end", entries.join(" el"))
        };
        let _ = writeln!(
            out,
            "\n# The export NAME of instance H, in `.[1]`: an object with its `kind`, or null.\n\
             def export_of($h; $name): setpath([1]; {lookup});"
        );
        out.push_str(
            "\n# Call the exported function NAME of instance H: `.[1]` holds the arguments, \
             then the results.\n\
             def invoke($h; $name; imports):\n  \
             .[1] as $args | export_of($h; $name) | .[1] as $e\n  \
             | if $e.kind != \"func\" then rt_linkerr(\"no exported function \\($name)\")\n    \
             else setpath([1]; $args) | setpath([4]; {\"op\": \"call\", \"ref\": $e.ref}) \
             | call(imports) end;\n",
        );
        out.push_str(
            "\n# The value of the exported global NAME of instance H.\n\
             def global_get($h; $name): export_of($h; $name) | .[.[1].slot];\n",
        );
        out.push_str(
            "\n# A world without instances; the glue owns `.[5]`.\n\
             def world: [0, null, null, {}, null, null, null, null];\n",
        );
        out
    }

    fn instantiate(&self) -> String {
        let m = self.module;
        let mut w = Out::default();
        w.piece("length as $I | setpath([$I]; null)");
        let resolve = |w: &mut Out, module: &str, name: &str| {
            w.piece(&format!(
                "setpath([4]; {{\"op\": \"resolve\", \"module\": {}, \"name\": {}}}) | imports | .[1] as $r",
                jq_string(module),
                jq_string(name)
            ));
        };
        let missing = |module: &str, name: &str| {
            format!(
                "rt_linkerr({})",
                jq_string(&format!("unknown import {module}.{name}"))
            )
        };
        let incompatible = |module: &str, name: &str| {
            format!(
                "rt_linkerr({})",
                jq_string(&format!("incompatible import type for {module}.{name}"))
            )
        };
        self.use_unit("rt/linkerr");
        let mut imps = Vec::new();
        for (i, imp) in m.imported_funcs.iter().enumerate() {
            resolve(&mut w, &imp.module, &imp.name);
            let on_missing = if is_wasi_module(&imp.module) && self.default_wasi {
                "1".to_string()
            } else {
                missing(&imp.module, &imp.name)
            };
            w.piece(&format!(
                "(if $r == null then {on_missing} elif $r.kind != \"func\" \
                 or ($r.type != null and $r.type != {}) then {} else $r.ref end) as $imp{i}",
                self.type_key_of(i as u32),
                incompatible(&imp.module, &imp.name)
            ));
            imps.push(format!("$imp{i}"));
        }
        if let Some(mem) = &m.imported_memory {
            resolve(&mut w, &mem.module, &mem.name);
            let max_check = match mem.max_pages {
                Some(max) => format!(" or .[$r.slot + 1] > {max}"),
                None => String::new(),
            };
            w.piece(&format!(
                "if $r == null then {} elif $r.kind != \"memory\" \
                 or (.[$r.slot] | length) < {}{max_check} then {} else . end",
                missing(&mem.module, &mem.name),
                mem.min_pages * 16384,
                incompatible(&mem.module, &mem.name)
            ));
            w.piece("$r.slot as $M");
        } else if let Some(mem) = &m.memory {
            if mem.min_pages > MAX_PAGES {
                w.piece("rt_linkerr(\"memory too large\")");
            }
            w.piece(&format!(
                "length as $M | setpath([$M]; {}({})) | setpath([$M + 1]; {})",
                self.rt("zeros"),
                mem.min_pages * 16384,
                mem.max_pages.unwrap_or(65536)
            ));
        } else {
            w.piece("null as $M");
        }
        for (i, g) in m.imported_globals.iter().enumerate() {
            resolve(&mut w, &g.module, &g.name);
            w.piece(&format!(
                "if $r == null then {} elif $r.kind != \"global\" or $r.type != \"{}\" \
                 or $r.mut != {} then {} else . end",
                missing(&g.module, &g.name),
                dewasm_backend::val_name(g.ty),
                g.mutable,
                incompatible(&g.module, &g.name)
            ));
            w.piece(&format!("$r.slot as $g{i}"));
        }
        for (i, t) in m.imported_tables.iter().enumerate() {
            resolve(&mut w, &t.module, &t.name);
            let max_check = match t.max {
                Some(max) => format!(" or .[$r.slot + 1] == null or .[$r.slot + 1] > {max}"),
                None => String::new(),
            };
            w.piece(&format!(
                "if $r == null then {} elif $r.kind != \"table\" \
                 or (.[$r.slot] | length) < {}{max_check} then {} else . end",
                missing(&t.module, &t.name),
                t.min,
                incompatible(&t.module, &t.name)
            ));
            w.piece(&format!("$r.slot as $T{i}"));
        }
        self.current.set(u32::MAX);
        for (k, g) in m.globals.iter().enumerate() {
            let i = m.imported_globals.len() + k;
            w.piece(&format!(
                "length as $g{i} | setpath([$g{i}]; {})",
                self.expr(&g.init)
            ));
        }
        for (k, t) in m.tables.iter().enumerate() {
            let i = m.imported_tables.len() + k;
            let max = match t.max {
                Some(max) => max.to_string(),
                None => "null".to_string(),
            };
            w.piece(&format!(
                "length as $T{i} | setpath([$T{i}]; {}(null; {})) | setpath([$T{i} + 1]; {max})",
                self.rt("fillarr"),
                t.min
            ));
        }
        for (i, data) in m.datas.iter().enumerate() {
            w.piece(&format!(
                "length as $D{i} | setpath([$D{i}]; {} | explode)",
                byte_string(&data.data)
            ));
        }
        for (i, elem) in m.elems.iter().enumerate() {
            let constant = !elem
                .items
                .iter()
                .any(|item| matches!(item, ElemItem::Global(_)));
            let items: Vec<String> = elem
                .items
                .iter()
                .map(|item| match item {
                    // A literal of constants compiles to one constant, any other to code per item.
                    ElemItem::Func(f) if constant => format!("[{f}, {}]", self.type_key_of(*f)),
                    ElemItem::Func(f) => format!("[$I, {f}, {}]", self.type_key_of(*f)),
                    ElemItem::Null => "null".to_string(),
                    ElemItem::Global(g) => format!(".[$g{g}]"),
                })
                .collect();
            let value = if constant {
                format!(
                    "[{}] | map(if . == null then null else [$I] + . end)",
                    items.join(", ")
                )
            } else {
                format!("[{}]", items.join(", "))
            };
            w.piece(&format!("length as $E{i} | setpath([$E{i}]; {value})"));
        }
        w.piece(&format!(
            "setpath([$I]; {{\"code\": {}, \"slots\": [{}], \"imp\": [{}]}})",
            jq_string(&self.name),
            self.slot_names().join(", "),
            imps.join(", ")
        ));
        if self.uses_and.get() {
            w.piece(&format!(
                "if .[6] == null then setpath([6]; {}) else . end",
                self.rt("andtable")
            ));
        }
        w.piece("setpath([4]; [$I, -1]) | instance(imports)");
        w.piece("setpath([1]; $I)");
        format!(
            "# Instantiate the module; the handle of the new instance is in `.[1]`.\n\
             # IMPORTS answers {{\"op\": \"resolve\", \"module\": M, \"name\": N}} in `.[4]`\n\
             # with an export as `export_of` gives it, or null.\n\
             # It answers {{\"op\": \"call\", \"ref\": REF}} with the results of the call,\n\
             # as `call` does, for a function export's REF.\n\
             def instantiate(imports):\n{};\n",
            w.close()
        )
    }

    /// The jq call of function `idx` from the function being emitted.
    /// A function defined before it, or itself, is called directly; any other through `run`.
    fn call_target(&self, idx: u32) -> String {
        let cur = self.current.get();
        if cur == u32::MAX
            || idx == cur
            || self.position[idx as usize] < self.position[cur as usize]
        {
            if cur == u32::MAX {
                // `init` follows every function.
                return self.func_name(idx);
            }
            self.func_name(idx)
        } else {
            format!("setpath([4]; [$I, {idx}]) | run")
        }
    }

    fn function(&self, idx: u32, func: &Func) -> String {
        let ty = &self.module.types[func.type_idx as usize];
        self.current.set(idx);
        self.fresh.set(0);
        self.real_brs.borrow_mut().clear();
        self.ret_reset.set(false);
        // Number the variables and count their reads.
        let mut vars = BTreeMap::new();
        let nlocals = ty.params.len() + func.locals.len();
        for i in 0..nlocals {
            vars.insert(Var::Local(i as u32), vars.len());
        }
        for t in &func.temps {
            vars.insert(Var::Temp(*t), vars.len());
        }
        let mut reads = vec![0u32; vars.len()];
        count_reads(&func.body, &vars, &mut reads);
        self.frame.set(frame_size(vars.len()));
        *self.vars.borrow_mut() = vars;
        *self.total_reads.borrow_mut() = reads;

        let tail = Tail {
            labels: Vec::new(),
            loop_head: None,
            func_end: true,
        };
        self.weight.set(0);
        self.rests.borrow_mut().clear();
        self.label_escaping.borrow_mut().clear();
        self.loop_carried.borrow_mut().clear();
        let mut body = Out::default();
        self.emit_seq(&mut body, &func.body, &tail);
        let body = body.close();

        let mut out = String::new();
        let params: Vec<String> = (0..ty.params.len()).map(|i| format!("$l{i}")).collect();
        let _ = writeln!(
            out,
            "def {}: .[1] as [$d{}{}] | if $d > {} then {} else",
            self.func_name(idx),
            if params.is_empty() { "" } else { ", " },
            params.join(", "),
            MAX_DEPTH - self.frame.get(),
            self.rt("exhausted")
        );
        // One binding for every variable: the parser nests each binding still open.
        let mut zeros = Vec::new();
        let mut names = Vec::new();
        for (k, t) in func.locals.iter().enumerate() {
            zeros.push(zero(*t));
            names.push(format!("$l{}", ty.params.len() + k));
        }
        let mut seen = BTreeSet::new();
        for t in &func.temps {
            let name = temp_name(*t);
            if seen.insert(name.clone()) {
                zeros.push(zero(t.ty));
                names.push(name);
            }
        }
        if !names.is_empty() {
            let _ = write!(out, "[{}] as [{}] | ", zeros.join(", "), names.join(", "));
        }
        out.push('\n');
        for def in self.rests.borrow_mut().drain(..) {
            out.push_str(&def);
        }
        if self.ret_reset.get() {
            let _ = write!(out, "({body}) | setpath([0]; 0)");
        } else {
            out.push_str(&body);
        }
        out.push_str("\nend;\n");
        out
    }

    /// The variables assigned in `stmts` that are read outside them.
    /// A read anywhere in a loop around them counts: the next iteration may make it.
    fn escaping(&self, stmts: &[Stmt]) -> Vec<Var> {
        let vars = self.vars.borrow();
        let mut assigned = BTreeSet::new();
        collect_assigned(stmts, &mut assigned);
        let mut inner = vec![0u32; vars.len()];
        count_reads(stmts, &vars, &mut inner);
        let total = self.total_reads.borrow();
        let loop_reads = self.loop_reads.borrow();
        assigned
            .into_iter()
            .filter(|v| {
                let id = vars[v];
                total[id] > inner[id] || loop_reads.as_ref().is_some_and(|r| r.contains(v))
            })
            .collect()
    }

    /// The variables assigned in a loop body that are read anywhere: they cross iterations.
    /// One read after the loop counts, since an iteration that does not assign it keeps it.
    fn carried(&self, stmts: &[Stmt]) -> Vec<Var> {
        let vars = self.vars.borrow();
        let mut assigned = BTreeSet::new();
        collect_assigned(stmts, &mut assigned);
        let total = self.total_reads.borrow();
        assigned
            .into_iter()
            .filter(|v| total[vars[v]] > 0)
            .collect()
    }

    /// Keep `vars` in `.[2]` across the end of a definition or a group, as an object.
    /// One object and one pattern take one binding, where a binding per variable would nest.
    /// The reader takes the keys it needs, so one write can serve several readers.
    fn spill(&self, vars: &[Var]) -> String {
        if vars.is_empty() {
            return String::new();
        }
        format!("setpath([2]; {{{}}})", var_list(vars))
    }

    /// Spill `vars` at the end of a sequence that `r` describes.
    /// A branch it left pending has written its own target's variables: they must stay.
    fn end_spill(&self, w: &mut Out, vars: &[Var], r: &SeqResult) {
        if r.dead || vars.is_empty() {
            return;
        }
        if r.pending.is_empty() {
            w.piece(&self.spill(vars));
        } else {
            w.piece(&format!(
                "if .[0] == 0 then {} else . end",
                self.spill(vars)
            ));
        }
    }

    fn reload(&self, w: &mut Out, vars: &[Var]) {
        if !vars.is_empty() {
            w.piece(&format!(".[2] as {{{}}}", var_list(vars)));
        }
    }

    /// Emit a statement sequence into the open chain `w`.
    fn emit_seq(&self, w: &mut Out, stmts: &[Stmt], tail: &Tail) -> SeqResult {
        let mut result = SeqResult::default();
        let mut guard_needed = false;
        let mut emitted = false;
        let last = stmts.iter().rposition(stmt_emits);
        let empty = Tail::default();
        for (i, stmt) in stmts.iter().enumerate() {
            if let Stmt::SourceLine(pos) = stmt {
                let file = &self.module.debug_files[pos.file as usize];
                let len = w.buf.len();
                let _ = write!(
                    w.buf,
                    "{MARK}{}:{}{MARK}",
                    file.replace(['\n', MARK], " "),
                    pos.line
                );
                self.marker_bytes
                    .set(self.marker_bytes.get() + w.buf.len() - len);
                continue;
            }
            if !stmt_emits(stmt) {
                continue;
            }
            if guard_needed {
                // A branch may be pending: the rest runs only when none is.
                w.buf.push_str("if .[0] == 0 then ");
                w.closers.push(" else . end");
            }
            // The code that closes each open construct stays in this definition.
            // So a deep nest moves a large body to a definition of its own as well.
            let deep = !emitted
                && self.nesting.get() >= CUT_NESTING
                && stmt_count(&stmts[i..]) >= CUT_NESTING_STMTS;
            if deep || (emitted && self.weight.get() > CUT_WEIGHT) {
                let r = self.cut(w, &stmts[i..], tail);
                result.dead = r.dead;
                result.pending.extend(r.pending);
                return result;
            }
            emitted = true;
            let t = if Some(i) == last { tail } else { &empty };
            let (len, weight, markers) = (w.buf.len(), self.weight.get(), self.marker_bytes.get());
            let r = self.emit_stmt(w, stmt, t);
            // A `--dwarf-line` marker is a comment: it must not move a cut.
            let markers = self.marker_bytes.get() - markers;
            self.weight.set(weight + w.buf.len() - len - markers);
            guard_needed = !r.pending.is_empty();
            result.pending.extend(r.pending);
            if r.dead {
                result.dead = true;
                // The statements after it are unreachable.
                return result;
            }
        }
        result
    }

    /// Emit `rest` as a definition of its own, called from here.
    /// jq bounds the code of one definition, and its parser bounds how deep a chain nests.
    /// The rest reads its variables from an array in `.[2]`, and leaves the ones read later there.
    /// It is defined at the start of the function, so a loop in it continues through `.[0]`.
    fn cut(&self, w: &mut Out, rest: &[Stmt], tail: &Tail) -> SeqResult {
        let weight = self.weight.replace(0);
        let nesting = self.nesting.replace(0);
        let markers = self.marker_bytes.get();
        let mut mentioned = BTreeSet::new();
        Stmt::any(rest, &mut |s| {
            let mut written = Vec::new();
            stmt_vars(
                s,
                &mut |v| {
                    mentioned.insert(v);
                },
                &mut |v| written.push(v),
            );
            mentioned.extend(written);
            // A branch out of the rest writes the variables its target reads back.
            let targets: Vec<&BrTarget> = match s {
                Stmt::Br(t) | Stmt::BrIf { target: t, .. } => vec![t],
                Stmt::BrTable {
                    targets, default, ..
                } => targets.iter().chain([default]).collect(),
                _ => Vec::new(),
            };
            for t in targets {
                if let BrTarget::Label { label, .. } = t {
                    for map in [&self.label_escaping, &self.loop_carried] {
                        if let Some(vars) = map.borrow().get(label) {
                            mentioned.extend(vars.iter().copied());
                        }
                    }
                }
            }
            false
        });
        let entry: Vec<Var> = mentioned.into_iter().collect();
        let exit = self.escaping(rest);
        let inner_tail = Tail {
            labels: tail.labels.clone(),
            loop_head: None,
            func_end: tail.func_end,
        };
        let mut inner = Out::default();
        self.reload(&mut inner, &entry);
        let r = self.emit_seq(&mut inner, rest, &inner_tail);
        self.end_spill(&mut inner, &exit, &r);
        let name = format!("k{}", self.rests.borrow().len());
        let def = format!("def {name}:\n{};\n", inner.close());
        self.rests.borrow_mut().push(def);
        let len = w.buf.len();
        if !entry.is_empty() {
            w.piece(&self.spill(&entry));
        }
        w.piece(&name);
        if !r.dead {
            self.reload(w, &exit);
        }
        self.weight.set(weight + w.buf.len() - len);
        self.nesting.set(nesting);
        // The markers of the rest went into its definition, not into `w`.
        self.marker_bytes.set(markers);
        r
    }

    fn emit_stmt(&self, w: &mut Out, stmt: &Stmt, tail: &Tail) -> SeqResult {
        let construct = matches!(
            stmt,
            Stmt::Block { .. } | Stmt::Loop { .. } | Stmt::If { .. }
        );
        if construct {
            self.nesting.set(self.nesting.get() + 1);
        }
        let r = self.emit_construct_or_simple(w, stmt, tail);
        if construct {
            self.nesting.set(self.nesting.get() - 1);
        }
        r
    }

    fn emit_construct_or_simple(&self, w: &mut Out, stmt: &Stmt, tail: &Tail) -> SeqResult {
        match stmt {
            Stmt::Block { label, body } => {
                self.emit_block(w, label.id, label.referenced, body, tail)
            }
            Stmt::Loop { label, body } => {
                if !label.referenced {
                    self.emit_seq(w, body, tail)
                } else {
                    self.emit_loop(w, label.id, body, tail)
                }
            }
            Stmt::If {
                label,
                cond,
                then,
                els,
            } => self.emit_if(w, label.id, label.referenced, cond, then, els, tail),
            _ => self.simple_stmt(w, stmt, tail),
        }
    }

    fn emit_block(
        &self,
        w: &mut Out,
        label: u32,
        referenced: bool,
        body: &[Stmt],
        tail: &Tail,
    ) -> SeqResult {
        let mut inner_tail = tail.clone();
        inner_tail.labels.push(label);
        if referenced {
            inner_tail.loop_head = None;
        }
        let escaping = if referenced {
            self.escaping(body)
        } else {
            Vec::new()
        };
        self.label_escaping
            .borrow_mut()
            .insert(label, escaping.clone());
        let mut inner = Out::default();
        let mut r = self.emit_seq(&mut inner, body, &inner_tail);
        self.label_escaping.borrow_mut().remove(&label);
        let real = self.real_brs.borrow_mut().remove(&label);
        r.pending.remove(&i64::from(label));
        if !real {
            // Every branch to the block falls through: its body is part of this chain.
            w.buf.push_str(&inner.buf);
            w.closers.extend(inner.closers);
            return r;
        }
        self.end_spill(&mut inner, &escaping, &r);
        w.buf.push('(');
        w.buf.push_str(&inner.close());
        w.buf.push_str(") |\n");
        self.reload(w, &escaping);
        w.piece(&format!(
            "if .[0] == {} then setpath([0]; 0) else . end",
            label + 1
        ));
        SeqResult {
            dead: false,
            pending: r.pending,
        }
    }

    fn emit_loop(&self, w: &mut Out, label: u32, body: &[Stmt], tail: &Tail) -> SeqResult {
        let carried = self.carried(body);
        let escaping = self.escaping(body);
        self.loop_carried
            .borrow_mut()
            .insert(label, carried.clone());
        let inner_tail = Tail {
            labels: tail.labels.clone(),
            loop_head: Some(label),
            func_end: tail.func_end,
        };
        let outermost = self.loop_reads.borrow().is_none();
        if outermost {
            let mut reads = BTreeSet::new();
            Stmt::any(body, &mut |s| {
                stmt_vars(
                    s,
                    &mut |v| {
                        reads.insert(v);
                    },
                    &mut |_| {},
                );
                false
            });
            *self.loop_reads.borrow_mut() = Some(reads);
        }
        let mut inner = Out::default();
        self.reload(&mut inner, &carried);
        let mut r = self.emit_seq(&mut inner, body, &inner_tail);
        self.loop_carried.borrow_mut().remove(&label);
        if outermost {
            *self.loop_reads.borrow_mut() = None;
        }
        self.end_spill(&mut inner, &escaping, &r);
        let real = self.real_brs.borrow_mut().remove(&label);
        r.pending.remove(&i64::from(label));
        let name = format!("L{label}");
        let spill = self.spill(&carried);
        if !spill.is_empty() {
            w.piece(&spill);
        }
        let body = inner.close();
        if real {
            let _ = write!(
                w.buf,
                "def {name}: ({body}) | if .[0] == {} then setpath([0]; 0) | {name} else . end;\n{name} |\n",
                label + 1
            );
        } else {
            let _ = write!(w.buf, "def {name}: {body};\n{name} |\n");
        }
        self.reload(w, &escaping);
        SeqResult {
            dead: r.dead,
            pending: r.pending,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_if(
        &self,
        w: &mut Out,
        label: u32,
        referenced: bool,
        cond: &Expr,
        then: &[Stmt],
        els: &[Stmt],
        tail: &Tail,
    ) -> SeqResult {
        let mut escaping = self.escaping(then);
        for v in self.escaping(els) {
            if !escaping.contains(&v) {
                escaping.push(v);
            }
        }
        self.label_escaping
            .borrow_mut()
            .insert(label, escaping.clone());
        let mut inner_tail = tail.clone();
        inner_tail.labels.push(label);
        if referenced || !escaping.is_empty() {
            inner_tail.loop_head = None;
        }
        let arm = |stmts: &[Stmt]| -> (String, SeqResult) {
            let mut o = Out::default();
            let r = self.emit_seq(&mut o, stmts, &inner_tail);
            self.end_spill(&mut o, &escaping, &r);
            (o.close(), r)
        };
        let c = self.cond(cond);
        let (t, mut tr) = arm(then);
        let (e, er) = if els.iter().any(stmt_emits) {
            arm(els)
        } else {
            let spill = self.spill(&escaping);
            (
                if spill.is_empty() {
                    ".".to_string()
                } else {
                    spill
                },
                SeqResult::default(),
            )
        };
        self.label_escaping.borrow_mut().remove(&label);
        let _ = writeln!(w.buf, "(if {c} then {t} else {e} end) |");
        self.reload(w, &escaping);
        let real = self.real_brs.borrow_mut().remove(&label);
        tr.pending.extend(er.pending);
        tr.pending.remove(&i64::from(label));
        if real {
            w.piece(&format!(
                "if .[0] == {} then setpath([0]; 0) else . end",
                label + 1
            ));
        }
        SeqResult {
            dead: tr.dead && er.dead && !real,
            pending: tr.pending,
        }
    }

    /// The code of a branch to `target`, as a chain of pieces.
    /// Returns whether it leaves a branch pending.
    /// The code of a branch to `target`.
    /// A `nested` branch sits inside an `if`, whose bindings end with it.
    /// So a fall-through there that moves values takes the path of any other branch.
    /// A branch whose `spill` is false leaves the spill to its caller.
    /// The caller writes `branch_spills`.
    fn branch(
        &self,
        target: &BrTarget,
        tail: &Tail,
        nested: bool,
        spill: bool,
    ) -> (String, SeqResult) {
        let mut o = Out::default();
        let mut r = SeqResult {
            dead: true,
            pending: BTreeSet::new(),
        };
        match target {
            BrTarget::Return { values } => {
                if !values.is_empty() {
                    o.piece(&self.set_results(values));
                }
                if !tail.func_end {
                    o.piece("setpath([0]; -1)");
                    self.ret_reset.set(true);
                    r.pending.insert(-1);
                }
            }
            BrTarget::Label {
                label,
                is_loop,
                assigns,
            } => {
                let moves: Vec<(String, String)> = assigns
                    .iter()
                    .map(|(d, s)| (temp_name(*d), temp_name(*s)))
                    .filter(|(d, s)| d != s)
                    .collect();
                if !moves.is_empty() {
                    let (dsts, srcs): (Vec<String>, Vec<String>) = moves.into_iter().unzip();
                    o.piece(&format!("[{}] as [{}]", srcs.join(", "), dsts.join(", ")));
                }
                let moved = !o.buf.is_empty();
                if *is_loop {
                    let carried = self
                        .loop_carried
                        .borrow()
                        .get(label)
                        .cloned()
                        .unwrap_or_default();
                    if spill && !carried.is_empty() {
                        o.piece(&self.spill(&carried));
                    }
                    if tail.loop_head == Some(*label) {
                        o.piece(&format!("L{label}"));
                    } else {
                        o.piece(&format!("setpath([0]; {})", label + 1));
                        self.real_brs.borrow_mut().insert(*label);
                        r.pending.insert(i64::from(*label));
                    }
                } else if tail.labels.contains(label) && !(nested && moved) {
                    // A fall-through: the code after it is the label's end.
                    r.dead = false;
                } else {
                    let escaping = self
                        .label_escaping
                        .borrow()
                        .get(label)
                        .cloned()
                        .unwrap_or_default();
                    if spill && !escaping.is_empty() {
                        o.piece(&self.spill(&escaping));
                    }
                    o.piece(&format!("setpath([0]; {})", label + 1));
                    self.real_brs.borrow_mut().insert(*label);
                    r.pending.insert(i64::from(*label));
                }
            }
        }
        (o.buf, r)
    }

    /// The variables a branch to `target` without value moves writes to `.[2]`.
    fn branch_spills(&self, target: &BrTarget, tail: &Tail) -> Vec<Var> {
        match target {
            BrTarget::Return { .. } => Vec::new(),
            BrTarget::Label { label, is_loop, .. } => {
                if *is_loop {
                    self.loop_carried
                        .borrow()
                        .get(label)
                        .cloned()
                        .unwrap_or_default()
                } else if tail.labels.contains(label) {
                    Vec::new()
                } else {
                    self.label_escaping
                        .borrow()
                        .get(label)
                        .cloned()
                        .unwrap_or_default()
                }
            }
        }
    }
}

impl<'a> Gen<'a> {
    fn set_results(&self, values: &[Expr]) -> String {
        match values {
            [v] => format!("setpath([1]; {})", self.expr(v)),
            vs => format!(
                "setpath([1]; [{}])",
                vs.iter()
                    .map(|v| self.expr(v))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        }
    }

    fn bind_results(&self, w: &mut Out, results: &[Temp]) {
        match results {
            [] => {}
            [r] => w.piece(&format!(".[1] as {}", temp_name(*r))),
            rs => w.piece(&format!(
                ".[1] as [{}]",
                rs.iter()
                    .map(|r| temp_name(*r))
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
        }
    }

    fn args(&self, args: &[Expr]) -> String {
        let mut parts = vec![format!("$d + {}", self.frame.get())];
        parts.extend(args.iter().map(|a| self.expr(a)));
        format!("[{}]", parts.join(", "))
    }

    /// Emit a statement that holds no statement sequence.
    fn simple_stmt(&self, w: &mut Out, stmt: &Stmt, tail: &Tail) -> SeqResult {
        let live = SeqResult::default();
        match stmt {
            Stmt::Assign { dst, expr } => {
                w.piece(&format!("({}) as {}", self.expr(expr), temp_name(*dst)));
            }
            Stmt::LocalSet { idx, expr } => {
                w.piece(&format!("({}) as $l{idx}", self.expr(expr)));
            }
            Stmt::GlobalSet { idx, expr } => {
                w.piece(&format!("setpath([$g{idx}]; {})", self.expr(expr)));
            }
            Stmt::Store {
                op,
                addr,
                value,
                offset,
            } => self.store(w, *op, addr, value, *offset),
            Stmt::Br(target) => {
                let (code, r) = self.branch(target, tail, false, true);
                w.buf.push_str(&code);
                return r;
            }
            Stmt::BrIf { cond, target } => {
                let (code, r) = self.branch(target, tail, true, true);
                if !r.dead {
                    // A fall-through either way; only the operand moves and the traps remain.
                    let _ = writeln!(w.buf, "(if {} then {code}. else . end) |", self.cond(cond));
                    return live;
                }
                let _ = write!(w.buf, "if {} then {code}. else ", self.cond(cond));
                w.closers.push(" end");
                return SeqResult {
                    dead: false,
                    pending: r.pending,
                };
            }
            Stmt::BrTable {
                index,
                targets,
                default,
            } => return self.br_table(w, index, targets, default, tail),
            Stmt::Return { values } => {
                let (code, r) = self.branch(
                    &BrTarget::Return {
                        values: values.clone(),
                    },
                    tail,
                    false,
                    true,
                );
                w.buf.push_str(&code);
                return r;
            }
            Stmt::Call {
                func,
                args,
                results,
            } => {
                w.piece(&format!("setpath([1]; {})", self.args(args)));
                w.piece(&self.call_target(*func));
                self.bind_results(w, results);
            }
            Stmt::CallIndirect {
                type_idx,
                table_index,
                index,
                args,
                results,
            } => {
                let key = jq_string(&type_key(
                    &self.module.types[*type_idx as usize],
                    dewasm_backend::val_name,
                ));
                let nres = self.module.types[*type_idx as usize].results.len();
                let normalize = if nres == 1 {
                    " | setpath([1]; .[1][0])"
                } else {
                    ""
                };
                let a = self.fresh();
                let i = self.fresh();
                let e = self.fresh();
                w.piece(&format!("{} as {a}", self.args(args)));
                w.piece(&format!("({}) as {i}", self.expr(index)));
                w.piece(&format!(".[$T{table_index}][{i}] as {e}"));
                w.piece(&format!(
                    "if {e} == null then (if {i} < (.[$T{table_index}] | length) then {} else {} end) \
                     elif {e}[2] != {key} then {} else . end",
                    self.rt("uninitialized"),
                    self.rt("undefined"),
                    self.rt("mismatch")
                ));
                w.piece(&format!(
                    "if {e}[0] == $I then setpath([1]; {a}) | setpath([4]; [$I, {e}[1]]) | run \
                     else setpath([1]; {a}[1:]) \
                     | setpath([4]; {{\"op\": \"call\", \"ref\": [{e}[0], {e}[1]]}}) | imports{normalize} end"
                ));
                self.bind_results(w, results);
            }
            Stmt::MemoryGrow { dst, delta } => {
                w.piece(&format!(
                    "setpath([{ARG_SLOT}]; [$M, {}]) | {}",
                    self.expr(delta),
                    self.rt("memgrow")
                ));
                w.piece(&format!(".[1] as {}", temp_name(*dst)));
            }
            Stmt::MemoryCopy { dst, src, len } => w.piece(&format!(
                "setpath([{ARG_SLOT}]; [$M, {}, {}, {}]) | {}",
                self.expr(dst),
                self.expr(src),
                self.expr(len),
                self.rt("memcopy")
            )),
            Stmt::MemoryFill { dst, val, len } => w.piece(&format!(
                "setpath([{ARG_SLOT}]; [$M, {}, {}, {}]) | {}",
                self.expr(dst),
                self.expr(val),
                self.expr(len),
                self.rt("memfill")
            )),
            Stmt::MemoryInit { seg, dst, src, len } => w.piece(&format!(
                "setpath([{ARG_SLOT}]; [$M, $D{seg}, {}, {}, {}]) | {}",
                self.expr(dst),
                self.expr(src),
                self.expr(len),
                self.rt("meminit")
            )),
            Stmt::DataDrop { seg } => w.piece(&format!("setpath([$D{seg}]; [])")),
            Stmt::TableInit {
                seg,
                table_index,
                dst,
                src,
                len,
            } => w.piece(&format!(
                "setpath([{ARG_SLOT}]; [$T{table_index}, $E{seg}, {}, {}, {}]) | {}",
                self.expr(dst),
                self.expr(src),
                self.expr(len),
                self.rt("tableinit")
            )),
            Stmt::TableCopy {
                dst_table,
                src_table,
                dst,
                src,
                len,
            } => w.piece(&format!(
                "setpath([{ARG_SLOT}]; [$T{dst_table}, $T{src_table}, {}, {}, {}]) | {}",
                self.expr(dst),
                self.expr(src),
                self.expr(len),
                self.rt("tablecopy")
            )),
            Stmt::ElemDrop { seg } => w.piece(&format!("setpath([$E{seg}]; [])")),
            Stmt::Unreachable => {
                w.piece(&self.rt("unreachable"));
                return SeqResult {
                    dead: true,
                    pending: BTreeSet::new(),
                };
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
        live
    }

    /// A `br_table`: a binary search over the index, down to one branch.
    fn br_table(
        &self,
        w: &mut Out,
        index: &Expr,
        targets: &[BrTarget],
        default: &BrTarget,
        tail: &Tail,
    ) -> SeqResult {
        let i = self.fresh();
        // Runs of equal targets, each one leaf of the search.
        let mut runs: Vec<(u32, &BrTarget)> = Vec::new();
        for (k, t) in targets.iter().enumerate() {
            match runs.last() {
                Some((_, last)) if same_target(last, t) => {}
                _ => runs.push((k as u32, t)),
            }
        }
        runs.push((targets.len() as u32, default));
        let mut result = SeqResult {
            dead: true,
            pending: BTreeSet::new(),
        };
        // Without value moves, one write to `.[2]` serves every target.
        let moves = runs.iter().any(|(_, t)| match t {
            BrTarget::Label { assigns, .. } => {
                assigns.iter().any(|(d, s)| temp_name(*d) != temp_name(*s))
            }
            BrTarget::Return { .. } => false,
        });
        let mut shared: Vec<Var> = Vec::new();
        if !moves {
            for (_, t) in &runs {
                for v in self.branch_spills(t, tail) {
                    if !shared.contains(&v) {
                        shared.push(v);
                    }
                }
            }
        }
        let mut leaves = Vec::new();
        for (_, t) in &runs {
            let (code, r) = self.branch(t, tail, true, moves);
            result.dead &= r.dead;
            result.pending.extend(r.pending);
            leaves.push(format!("{code}."));
        }
        fn tree(i: &str, runs: &[(u32, &BrTarget)], leaves: &[String]) -> String {
            if runs.len() == 1 {
                return leaves[0].clone();
            }
            let mid = runs.len() / 2;
            format!(
                "if {i} < {} then {} else {} end",
                runs[mid].0,
                tree(i, &runs[..mid], &leaves[..mid]),
                tree(i, &runs[mid..], &leaves[mid..])
            )
        }
        let spill = if shared.is_empty() {
            String::new()
        } else {
            format!("{} | ", self.spill(&shared))
        };
        let _ = writeln!(
            w.buf,
            "(({}) as {i} | {spill}{}) |",
            self.expr(index),
            tree(&i, &runs, &leaves)
        );
        if !result.dead {
            // Some target falls through, so the code after it runs.
            result.dead = false;
        }
        result
    }

    /// The effective address of an access: the base plus the static offset.
    fn address(&self, addr: &Expr, offset: u64) -> String {
        if let Expr::I32Const(base) = addr {
            return (u64::from(*base) + offset).to_string();
        }
        if offset == 0 {
            self.expr(addr)
        } else {
            format!("{} + {offset}", self.expr(addr))
        }
    }

    /// The word, as a number, of the 32-bit load at `a`.
    /// An aligned word is read in place; any other goes through `rt_ld32`.
    fn load32(&self, addr: &Expr, offset: u64) -> String {
        if let Expr::I32Const(base) = addr {
            let a = u64::from(*base) + offset;
            if a.is_multiple_of(4) {
                let wv = self.fresh();
                return format!(
                    "(.[$M][{}] as {wv} | if {wv} == null then {} else {wv} end)",
                    a / 4,
                    self.rt("oob")
                );
            }
        }
        let a = self.fresh();
        let wv = self.fresh();
        format!(
            "(({}) as {a} | .[$M][{a} / 4] as {wv} | if {a} % 4 == 0 and {wv} != null then {wv} \
             else setpath([{ARG_SLOT}]; [$M, {a}]) | {} end)",
            self.address(addr, offset),
            self.rt("ld32")
        )
    }

    fn load64(&self, addr: &Expr, offset: u64) -> String {
        let a = self.fresh();
        let h = self.fresh();
        format!(
            "(({}) as {a} | .[$M][{a} / 4 + 1] as {h} | if {a} % 4 == 0 and {h} != null \
             then [{h}, .[$M][{a} / 4]] else setpath([{ARG_SLOT}]; [$M, {a}]) | {} end)",
            self.address(addr, offset),
            self.rt("ld64")
        )
    }

    fn load8(&self, addr: &Expr, offset: u64) -> String {
        let a = self.fresh();
        let wv = self.fresh();
        format!(
            "(({}) as {a} | .[$M][{a} / 4] as {wv} | if {wv} == null then {} \
             else ({wv} / [1, 256, 65536, 16777216][{a} % 4] | floor) % 256 end)",
            self.address(addr, offset),
            self.rt("oob")
        )
    }

    fn load16(&self, addr: &Expr, offset: u64) -> String {
        let a = self.fresh();
        let wv = self.fresh();
        format!(
            "(({}) as {a} | .[$M][{a} / 4] as {wv} | if {a} % 4 < 3 and {wv} != null \
             then ({wv} / [1, 256, 65536][{a} % 4] | floor) % 65536 \
             else setpath([{ARG_SLOT}]; [$M, {a}]) | {} end)",
            self.address(addr, offset),
            self.rt("ld16")
        )
    }

    fn load(&self, op: LoadOp, addr: &Expr, offset: u64) -> String {
        use LoadOp::*;
        match op {
            I32Load => self.load32(addr, offset),
            I64Load => self.load64(addr, offset),
            F32Load => format!(
                "({} | {})",
                self.load32(addr, offset),
                self.rt("f32frombits")
            ),
            F64Load => format!(
                "({} | {})",
                self.load64(addr, offset),
                self.rt("f64frombits")
            ),
            I32Load8U => self.load8(addr, offset),
            I32Load16U => self.load16(addr, offset),
            I32Load8S => format!("({} | {})", self.load8(addr, offset), self.rt("ext8s")),
            I32Load16S => format!("({} | {})", self.load16(addr, offset), self.rt("ext16s")),
            I64Load8U => format!("[0, {}]", self.load8(addr, offset)),
            I64Load16U => format!("[0, {}]", self.load16(addr, offset)),
            I64Load32U => format!("[0, {}]", self.load32(addr, offset)),
            I64Load8S => format!(
                "({} | {} | {})",
                self.load8(addr, offset),
                self.rt("ext8s"),
                self.rt("i64extend32s")
            ),
            I64Load16S => format!(
                "({} | {} | {})",
                self.load16(addr, offset),
                self.rt("ext16s"),
                self.rt("i64extend32s")
            ),
            I64Load32S => format!(
                "({} | {})",
                self.load32(addr, offset),
                self.rt("i64extend32s")
            ),
        }
    }

    /// A store; nothing is written when any byte is outside the memory, as wasm requires.
    fn store(&self, w: &mut Out, op: StoreOp, addr: &Expr, value: &Expr, offset: u64) {
        use StoreOp::*;
        // The bindings sit inside the statement's parentheses, so they end with it.
        // jq's parser nests every binding still open, and a long function has many statements.
        let address = self.address(addr, offset);
        let (a, bind_a) = if is_atom(&address) {
            (address, String::new())
        } else {
            let a = self.fresh();
            (a.clone(), format!("({address}) as {a} | "))
        };
        let value = match op {
            F32Store => format!("{} | {}", self.expr(value), self.rt("f32bits")),
            F64Store => format!("{} | {}", self.expr(value), self.rt("f64bits")),
            I64Store8 | I64Store16 | I64Store32 => format!("{} | .[1]", self.expr(value)),
            _ => self.expr(value),
        };
        let (v, bind_v) = if is_atom(&value) {
            (value, String::new())
        } else {
            let v = self.fresh();
            (v.clone(), format!("({value}) as {v} | "))
        };
        let code = match op {
            I32Store | F32Store | I64Store32 => format!(
                "if {a} % 4 == 0 and .[$M][{a} / 4] != null then setpath([$M, {a} / 4]; {v}) \
                 else setpath([{ARG_SLOT}]; [$M, {a}, {v}]) | {} end",
                self.rt("st32")
            ),
            I64Store | F64Store => format!(
                "if {a} % 4 == 0 and .[$M][{a} / 4 + 1] != null \
                 then setpath([$M, {a} / 4]; {v}[1]) | setpath([$M, {a} / 4 + 1]; {v}[0]) \
                 else setpath([{ARG_SLOT}]; [$M, {a}, {v}]) | {} end",
                self.rt("st64")
            ),
            I32Store8 | I64Store8 => {
                let wv = self.fresh();
                let p = self.fresh();
                format!(
                    ".[$M][{a} / 4] as {wv} | if {wv} == null then {} \
                     else [1, 256, 65536, 16777216][{a} % 4] as {p} \
                     | setpath([$M, {a} / 4]; {wv} + ({v} % 256 - ({wv} / {p} | floor) % 256) * {p}) end",
                    self.rt("oob")
                )
            }
            I32Store16 | I64Store16 => {
                let wv = self.fresh();
                let p = self.fresh();
                format!(
                    ".[$M][{a} / 4] as {wv} | if {a} % 4 < 3 and {wv} != null \
                     then [1, 256, 65536][{a} % 4] as {p} \
                     | setpath([$M, {a} / 4]; {wv} + ({v} % 65536 - ({wv} / {p} | floor) % 65536) * {p}) \
                     else setpath([{ARG_SLOT}]; [$M, {a}, {v}]) | {} end",
                    self.rt("st16")
                )
            }
        };
        w.piece(&format!("({bind_a}{bind_v}{code})"));
    }

    /// Bind `e` to a fresh variable unless it is one already, and apply `f` to the name.
    fn bind(&self, e: String, f: impl FnOnce(&str) -> String) -> String {
        if is_atom(&e) {
            return f(&e);
        }
        let v = self.fresh();
        format!("(({e}) as {v} | {})", f(&v))
    }

    fn expr(&self, expr: &Expr) -> String {
        match expr {
            Expr::I32Const(v) => v.to_string(),
            Expr::I64Const(v) => i64_literal(*v),
            Expr::F32Const(bits) => f32_literal(*bits),
            Expr::F64Const(bits) => f64_literal(*bits),
            Expr::Temp(t) => temp_name(*t),
            Expr::LocalGet(idx) => format!("$l{idx}"),
            Expr::GlobalGet(idx) => format!(".[$g{idx}]"),
            Expr::Un(op, a) => self.un(*op, a),
            Expr::Bin(op, a, b) => self.bin(*op, a, b),
            Expr::Load { op, addr, offset } => self.load(*op, addr, *offset),
            Expr::Select { cond, then, els } => format!(
                "(if {} then {} else {} end)",
                self.cond(cond),
                self.expr(then),
                self.expr(els)
            ),
            Expr::MemorySize => "((.[$M] | length) / 16384)".to_string(),
        }
    }

    /// An expression in boolean context: a jq boolean, not the i32 0 or 1.
    /// jq counts 0 as true, so an integer is compared with 0.
    fn cond(&self, e: &Expr) -> String {
        match e {
            Expr::Un(UnOp::I32Eqz, a) => format!("{} == 0", self.atom(a)),
            Expr::Un(UnOp::I64Eqz, a) => format!("{} == [0, 0]", self.atom(a)),
            Expr::Bin(op, a, b) if comparison(*op).is_some() => self.compare(*op, a, b),
            _ => format!("{} != 0", self.atom(e)),
        }
    }

    /// `e` rendered as an operand of a comparison or an arithmetic operator.
    fn atom(&self, e: &Expr) -> String {
        let s = self.expr(e);
        if is_atom(&s) || s.starts_with('(') && balanced_outer(&s) {
            s
        } else {
            format!("({s})")
        }
    }

    fn compare(&self, op: BinOp, a: &Expr, b: &Expr) -> String {
        let (rel, view) = comparison(op).expect("a comparison");
        let ra = self.atom(a);
        let rb = self.atom(b);
        match view {
            CompareOperands::IntEq | CompareOperands::Unsigned32 | CompareOperands::Unsigned64 => {
                format!("{ra} {rel} {rb}")
            }
            CompareOperands::Signed32 => {
                let flip = |e: &Expr, r: &str| match e {
                    Expr::I32Const(c) => (c ^ 0x8000_0000).to_string(),
                    _ => format!("(({r} + 2147483648) % {M32})"),
                };
                format!("{} {rel} {}", flip(a, &ra), flip(b, &rb))
            }
            CompareOperands::Signed64 => {
                let flip = |e: &Expr, r: &str| match e {
                    Expr::I64Const(c) => i64_literal(c ^ (1 << 63)),
                    _ => format!("({r} | {})", self.rt("i64flip")),
                };
                format!("{} {rel} {}", flip(a, &ra), flip(b, &rb))
            }
            // jq orders a NaN below every number, so each order excludes a NaN operand.
            CompareOperands::Float => match rel {
                "<" | "<=" => self.bind(ra, |x| format!("({x} {rel} {rb} and {x} == {x})")),
                ">" | ">=" => self.bind(rb, |y| format!("({ra} {rel} {y} and {y} == {y})")),
                _ => format!("{ra} {rel} {rb}"),
            },
        }
    }

    fn un(&self, op: UnOp, a: &Expr) -> String {
        use UnOp::*;
        let ra = self.atom(a);
        let call = |unit: &str| format!("({ra} | {})", self.rt(unit));
        let f32 = |inner: String| format!("({inner} | {})", self.rt("f32"));
        match op {
            I32Eqz | I64Eqz => format!(
                "(if {} then 1 else 0 end)",
                self.cond(&Expr::Un(op, Box::new(a.clone())))
            ),
            I32Clz => call("clz32"),
            I32Ctz => call("ctz32"),
            I32Popcnt => call("popcnt32"),
            I64Clz => call("i64clz"),
            I64Ctz => call("i64ctz"),
            I64Popcnt => call("i64popcnt"),
            F32Abs | F64Abs => format!("({ra} | fabs)"),
            F32Neg | F64Neg => format!("({ra} * -1)"),
            F32Ceil | F64Ceil => format!("({ra} | ceil)"),
            F32Floor | F64Floor => format!("({ra} | floor)"),
            F32Trunc | F64Trunc => format!("({ra} | trunc)"),
            F32Nearest | F64Nearest => format!("({ra} | nearbyint)"),
            F32Sqrt => f32(format!("({ra} | sqrt)")),
            F64Sqrt => format!("({ra} | sqrt)"),
            I32WrapI64 => format!("{ra}[1]"),
            I64ExtendI32U => format!("[0, {ra}]"),
            I64ExtendI32S => call("i64extend32s"),
            I32TruncF32S | I32TruncF64S => {
                self.trunc_checked(ra, -2147483649.0, 2147483648.0, "truncs32")
            }
            I32TruncF32U | I32TruncF64U => self.trunc_checked(ra, -1.0, 4294967296.0, "truncu32"),
            I64TruncF32S | I64TruncF64S => {
                self.trunc_checked(ra, -9223372036854777856.0, 9223372036854775808.0, "f2i64")
            }
            I64TruncF32U | I64TruncF64U => {
                self.trunc_checked(ra, -1.0, 18446744073709551616.0, "f2i64")
            }
            I32TruncSatF32S | I32TruncSatF64S => call("sats32"),
            I32TruncSatF32U | I32TruncSatF64U => call("satu32"),
            I64TruncSatF32S | I64TruncSatF64S => call("sats64"),
            I64TruncSatF32U | I64TruncSatF64U => call("satu64"),
            F32ConvertI32S => f32(format!("({ra} | {})", self.rt("s32"))),
            F32ConvertI32U => f32(ra),
            F64ConvertI32S => format!("({ra} | {})", self.rt("s32")),
            F64ConvertI32U => ra,
            F32ConvertI64S => call("i64tof32s"),
            F32ConvertI64U => call("i64tof32u"),
            F64ConvertI64S => call("i64tof64s"),
            F64ConvertI64U => call("i64tof64u"),
            F32DemoteF64 => call("f32"),
            // A double holding an f32 value is that value as an f64.
            F64PromoteF32 => ra,
            I32ReinterpretF32 => call("f32bits"),
            I64ReinterpretF64 => call("f64bits"),
            F32ReinterpretI32 => call("f32frombits"),
            F64ReinterpretI64 => call("f64frombits"),
            I32Extend8S => format!("({ra} % 256 | {})", self.rt("ext8s")),
            I32Extend16S => format!("({ra} % 65536 | {})", self.rt("ext16s")),
            I64Extend8S => format!(
                "({ra}[1] % 256 | {} | {})",
                self.rt("ext8s"),
                self.rt("i64extend32s")
            ),
            I64Extend16S => format!(
                "({ra}[1] % 65536 | {} | {})",
                self.rt("ext16s"),
                self.rt("i64extend32s")
            ),
            I64Extend32S => format!("({ra}[1] | {})", self.rt("i64extend32s")),
        }
    }

    /// A trapping truncation: the operand must truncate into the open interval (LO, HI).
    /// The checks sit here, where `.` is the world the trap carries.
    fn trunc_checked(&self, ra: String, lo: f64, hi: f64, unit: &str) -> String {
        let lo = f64_literal(lo.to_bits());
        let hi = f64_literal(hi.to_bits());
        let inv = self.rt("invalidconv");
        let ovf = self.rt("overflow");
        let unit = self.rt(unit);
        self.bind(ra, |x| {
            format!(
                "if {x} != {x} then {inv} elif {x} <= {lo} or {x} >= {hi} then {ovf} \
                 else {x} | trunc | {unit} end"
            )
        })
    }

    fn i32_and_const(&self, a: &Expr, c: u32) -> String {
        let ra = self.atom(a);
        match c {
            0 => format!("({ra} | 0)"),
            0xffff_ffff => ra,
            c if c.wrapping_add(1) & c == 0 => format!("({ra} % {})", u64::from(c) + 1),
            c if (!c).wrapping_add(1) & !c == 0 => {
                let k = u64::from(!c) + 1;
                self.bind(ra, |x| format!("({x} - {x} % {k})"))
            }
            c => {
                let runs = bit_runs(u64::from(c));
                if runs.len() <= 2 {
                    self.bind(ra, |x| {
                        let terms: Vec<String> = runs
                            .iter()
                            .map(|(lo, len)| {
                                let p = 1u64 << lo;
                                let m = 1u64 << len;
                                if *lo == 0 {
                                    format!("{x} % {m}")
                                } else {
                                    format!("(({x} / {p} | floor) % {m}) * {p}")
                                }
                            })
                            .collect();
                        format!("({})", terms.join(" + "))
                    })
                } else {
                    self.uses_and.set(true);
                    format!("([{ra}, {c}, .[6]] | {})", self.rt("and32"))
                }
            }
        }
    }

    fn bin(&self, op: BinOp, a: &Expr, b: &Expr) -> String {
        use BinOp::*;
        if comparison(op).is_some() {
            return format!("(if {} then 1 else 0 end)", self.compare(op, a, b));
        }
        let ra = self.atom(a);
        let pair = |unit: &str| format!("([{ra}, {}] | {})", self.expr(b), self.rt(unit));
        let table = |unit: &str| {
            self.uses_and.set(true);
            format!("([{ra}, {}, .[6]] | {})", self.expr(b), self.rt(unit))
        };
        let f32 = |inner: String| format!("({inner} | {})", self.rt("f32"));
        let const_of = |e: &Expr| match e {
            Expr::I32Const(c) => Some(*c),
            _ => None,
        };
        match op {
            I32Add => format!("(({ra} + {}) % {M32})", self.atom(b)),
            I32Sub => format!("(({ra} - {} + {M32}) % {M32})", self.atom(b)),
            I32Mul => match (const_of(a), const_of(b)) {
                (_, Some(c)) if c < 1 << 21 => format!("(({ra} * {c}) % {M32})"),
                (Some(c), _) if c < 1 << 21 => format!("(({c} * {}) % {M32})", self.atom(b)),
                _ => pair("mul32"),
            },
            I32DivU | I32RemU => {
                let rb = self.atom(b);
                let div0 = self.rt("div0");
                let rem = op == I32RemU;
                self.bind(ra, |x| {
                    self.bind(rb, |y| {
                        let q = if rem {
                            format!("{x} % {y}")
                        } else {
                            format!("({x} / {y} | floor)")
                        };
                        match const_of(b) {
                            Some(c) if c != 0 => format!("({q})"),
                            _ => format!("(if {y} == 0 then {div0} else {q} end)"),
                        }
                    })
                })
            }
            I32DivS | I32RemS => {
                let rb = self.atom(b);
                let div0 = self.rt("div0");
                let ovf = self.rt("overflow");
                let unit = self.rt(if op == I32DivS { "divs32" } else { "rems32" });
                self.bind(ra, |x| {
                    self.bind(rb, |y| {
                        let overflow = if op == I32DivS {
                            format!("elif {x} == 2147483648 and {y} == 4294967295 then {ovf} ")
                        } else {
                            String::new()
                        };
                        format!("(if {y} == 0 then {div0} {overflow}else [{x}, {y}] | {unit} end)")
                    })
                })
            }
            I32And => match (const_of(a), const_of(b)) {
                (_, Some(c)) => self.i32_and_const(a, c),
                (Some(c), _) => self.i32_and_const(b, c),
                _ => table("and32"),
            },
            I32Or => match const_of(b) {
                Some(c) if bit_runs(u64::from(c)).len() <= 2 => {
                    let and = self.i32_and_const(&Expr::Temp(PLACEHOLDER), c);
                    self.bind(ra, |x| {
                        format!("({x} + {c} - {})", and.replace(PLACEHOLDER_NAME, x))
                    })
                }
                _ => table("or32"),
            },
            I32Xor => match const_of(b) {
                Some(0xffff_ffff) => format!("(4294967295 - {ra})"),
                Some(c) if bit_runs(u64::from(c)).len() <= 2 => {
                    let and = self.i32_and_const(&Expr::Temp(PLACEHOLDER), c);
                    self.bind(ra, |x| {
                        format!("({x} + {c} - 2 * {})", and.replace(PLACEHOLDER_NAME, x))
                    })
                }
                _ => table("xor32"),
            },
            I32Shl | I32ShrU | I32ShrS => match shift_count_mode(b, 32, SHIFT_LIMIT) {
                ShiftCountMode::Identity => ra,
                ShiftCountMode::Constant(k) => {
                    let p = 1u64 << k;
                    match op {
                        I32Shl => format!("(({ra} % {}) * {p})", 1u64 << (32 - k)),
                        I32ShrU => format!("({ra} / {p} | floor)"),
                        _ => format!("([{ra}, {k}] | {})", self.rt("shrs32")),
                    }
                }
                mode => {
                    let count = self.shift_count(b, mode, 32);
                    let unit = match op {
                        I32Shl => "shl32",
                        I32ShrU => "shru32",
                        _ => "shrs32",
                    };
                    format!("([{ra}, {count}] | {})", self.rt(unit))
                }
            },
            I32Rotl => pair("rotl32"),
            I32Rotr => pair("rotr32"),
            I64Add => pair("i64add"),
            I64Sub => pair("i64sub"),
            I64Mul => pair("i64mul"),
            I64DivU | I64RemU | I64DivS | I64RemS => {
                let rb = self.atom(b);
                let div0 = self.rt("div0");
                let ovf = self.rt("overflow");
                let unit = self.rt(match op {
                    I64DivU => "i64divu",
                    I64RemU => "i64remu",
                    I64DivS => "i64divs",
                    _ => "i64rems",
                });
                self.bind(ra, |x| {
                    self.bind(rb, |y| {
                        let overflow = if op == I64DivS {
                            format!(
                                "elif {x} == [2147483648, 0] and {y} == [4294967295, 4294967295] \
                                 then {ovf} "
                            )
                        } else {
                            String::new()
                        };
                        format!(
                            "(if {y} == [0, 0] then {div0} {overflow}else [{x}, {y}] | {unit} end)"
                        )
                    })
                })
            }
            I64And | I64Or | I64Xor => {
                let unit = match op {
                    I64And => "and32",
                    I64Or => "or32",
                    _ => "xor32",
                };
                self.uses_and.set(true);
                let rb = self.atom(b);
                let u = self.rt(unit);
                self.bind(ra, |x| {
                    self.bind(rb, |y| {
                        format!(
                            "(.[6] as $tab | [([{x}[0], {y}[0], $tab] | {u}), ([{x}[1], {y}[1], $tab] | {u})])"
                        )
                    })
                })
            }
            I64Shl | I64ShrU | I64ShrS => {
                let unit = match op {
                    I64Shl => "i64shl",
                    I64ShrU => "i64shru",
                    _ => "i64shrs",
                };
                match shift_count_mode(b, 64, SHIFT_LIMIT) {
                    ShiftCountMode::Identity => ra,
                    ShiftCountMode::Constant(k) => format!("([{ra}, {k}] | {})", self.rt(unit)),
                    mode => {
                        let count = self.shift_count(b, mode, 64);
                        format!("([{ra}, {count}] | {})", self.rt(unit))
                    }
                }
            }
            I64Rotl => format!(
                "([{ra}, {}[1] % 64] | {})",
                self.atom(b),
                self.rt("i64rotl")
            ),
            I64Rotr => format!(
                "([{ra}, {}[1] % 64] | {})",
                self.atom(b),
                self.rt("i64rotr")
            ),
            F32Add => f32(format!("({ra} + {})", self.atom(b))),
            F32Sub => f32(format!("({ra} - {})", self.atom(b))),
            F32Mul => f32(format!("({ra} * {})", self.atom(b))),
            F32Div => f32(pair("fdiv")),
            F64Add => format!("({ra} + {})", self.atom(b)),
            F64Sub => format!("({ra} - {})", self.atom(b)),
            F64Mul => format!("({ra} * {})", self.atom(b)),
            F64Div => pair("fdiv"),
            F32Min | F64Min => pair("fmin"),
            F32Max | F64Max => pair("fmax"),
            F32Copysign | F64Copysign => pair("copysign"),
            _ => unreachable!("op {op:?} is a comparison"),
        }
    }

    /// A shift count reduced modulo `bits`, as `shift_count_mode` allows.
    fn shift_count(&self, b: &Expr, mode: ShiftCountMode, bits: u32) -> String {
        let rb = self.atom(b);
        let low = if bits == 64 { format!("{rb}[1]") } else { rb };
        match mode {
            ShiftCountMode::InRange => low,
            _ => format!("({low} % {bits})"),
        }
    }
}

/// A temp that stands for an operand already bound to a variable.
const PLACEHOLDER: Temp = Temp {
    depth: u32::MAX,
    ty: ValType::I32,
};
const PLACEHOLDER_NAME: &str = "$t4294967295i";

/// The bound `shift_count_mode` judges a count's rendering against.
/// Every rendering here is masked, so the bound only needs to exceed every masked value.
const SHIFT_LIMIT: i128 = 1 << 53;

/// The runs of set bits of `c`, as (lowest bit, length).
fn bit_runs(c: u64) -> Vec<(u32, u32)> {
    let mut runs = Vec::new();
    let mut bit = 0;
    while bit < 64 {
        if c >> bit & 1 == 1 {
            let start = bit;
            while bit < 64 && c >> bit & 1 == 1 {
                bit += 1;
            }
            runs.push((start, bit - start));
        } else {
            bit += 1;
        }
    }
    runs
}

/// Whether `s` needs no parentheses as an operand: a variable, a number, or a path.
/// The statements in `stmts`, nested ones included.
fn stmt_count(stmts: &[Stmt]) -> usize {
    let mut n = 0;
    Stmt::any(stmts, &mut |s| {
        if !matches!(s, Stmt::SourceLine(_)) {
            n += 1;
        }
        false
    });
    n
}

/// `$a, $b`: the short form jq reads as the keys `a` and `b`, in an object and in a pattern.
fn var_list(vars: &[Var]) -> String {
    vars.iter()
        .map(|v| var_name(*v))
        .collect::<Vec<_>>()
        .join(", ")
}

fn is_atom(s: &str) -> bool {
    let s = s.trim();
    if let Some(name) = s.strip_prefix('$') {
        return name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    }
    if s.chars().all(|c| c.is_ascii_digit()) {
        return !s.is_empty();
    }
    s.starts_with(".[$g")
        && s.ends_with(']')
        && s[4..s.len() - 1].chars().all(|c| c.is_ascii_digit())
}

/// Whether the parentheses that open `s` close at its end.
fn balanced_outer(s: &str) -> bool {
    let mut depth = 0i32;
    let mut in_str = false;
    let mut esc = false;
    for (i, c) in s.char_indices() {
        if in_str {
            if esc {
                esc = false;
            } else if c == '\\' {
                esc = true;
            } else if c == '"' {
                in_str = false;
            }
            continue;
        }
        match c {
            '"' => in_str = true,
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 && i != s.len() - 1 {
                    return false;
                }
            }
            _ => {}
        }
    }
    depth == 0
}

fn same_target(a: &BrTarget, b: &BrTarget) -> bool {
    match (a, b) {
        (
            BrTarget::Label {
                label: la,
                is_loop: ia,
                assigns: aa,
            },
            BrTarget::Label {
                label: lb,
                is_loop: ib,
                assigns: ab,
            },
        ) => la == lb && ia == ib && aa == ab,
        _ => false,
    }
}

/// Visit every variable an expression reads.
fn expr_reads(e: &Expr, f: &mut impl FnMut(Var)) {
    match e {
        Expr::Temp(t) => f(Var::Temp(*t)),
        Expr::LocalGet(i) => f(Var::Local(*i)),
        Expr::Un(_, a) => expr_reads(a, f),
        Expr::Bin(_, a, b) => {
            expr_reads(a, f);
            expr_reads(b, f);
        }
        Expr::Load { addr, .. } => expr_reads(addr, f),
        Expr::Select { cond, then, els } => {
            expr_reads(cond, f);
            expr_reads(then, f);
            expr_reads(els, f);
        }
        Expr::I32Const(_)
        | Expr::I64Const(_)
        | Expr::F32Const(_)
        | Expr::F64Const(_)
        | Expr::GlobalGet(_)
        | Expr::MemorySize => {}
    }
}

/// Visit the reads and the writes of one statement, not of the statements nested in it.
fn stmt_vars(stmt: &Stmt, read: &mut impl FnMut(Var), write: &mut impl FnMut(Var)) {
    let target = |t: &BrTarget, read: &mut dyn FnMut(Var), write: &mut dyn FnMut(Var)| match t {
        BrTarget::Return { values } => {
            for v in values {
                expr_reads(v, &mut |x| read(x));
            }
        }
        BrTarget::Label { assigns, .. } => {
            for (d, s) in assigns {
                read(Var::Temp(*s));
                write(Var::Temp(*d));
            }
        }
    };
    match stmt {
        Stmt::Assign { dst, expr } => {
            expr_reads(expr, read);
            write(Var::Temp(*dst));
        }
        Stmt::LocalSet { idx, expr } => {
            expr_reads(expr, read);
            write(Var::Local(*idx));
        }
        Stmt::GlobalSet { expr, .. } => expr_reads(expr, read),
        Stmt::Store { addr, value, .. } => {
            expr_reads(addr, read);
            expr_reads(value, read);
        }
        Stmt::If { cond, .. } => expr_reads(cond, read),
        Stmt::Br(t) => target(t, read, write),
        Stmt::BrIf { cond, target: t } => {
            expr_reads(cond, read);
            target(t, read, write);
        }
        Stmt::BrTable {
            index,
            targets,
            default,
        } => {
            expr_reads(index, read);
            for t in targets.iter().chain([default]) {
                target(t, read, write);
            }
        }
        Stmt::Return { values } => {
            for v in values {
                expr_reads(v, read);
            }
        }
        Stmt::Call { args, results, .. } => {
            for a in args {
                expr_reads(a, read);
            }
            for r in results {
                write(Var::Temp(*r));
            }
        }
        Stmt::CallIndirect {
            index,
            args,
            results,
            ..
        } => {
            for a in args {
                expr_reads(a, read);
            }
            expr_reads(index, read);
            for r in results {
                write(Var::Temp(*r));
            }
        }
        Stmt::MemoryGrow { dst, delta } => {
            expr_reads(delta, read);
            write(Var::Temp(*dst));
        }
        Stmt::MemoryCopy { dst, src, len }
        | Stmt::MemoryInit { dst, src, len, .. }
        | Stmt::TableInit { dst, src, len, .. }
        | Stmt::TableCopy { dst, src, len, .. } => {
            expr_reads(dst, read);
            expr_reads(src, read);
            expr_reads(len, read);
        }
        Stmt::MemoryFill { dst, val, len } => {
            expr_reads(dst, read);
            expr_reads(val, read);
            expr_reads(len, read);
        }
        Stmt::ReturnCall { args, .. } | Stmt::Throw { args, .. } => {
            for a in args {
                expr_reads(a, read);
            }
        }
        Stmt::ReturnCallIndirect { index, args, .. } => {
            for a in args {
                expr_reads(a, read);
            }
            expr_reads(index, read);
        }
        Stmt::ThrowRef { exn } => expr_reads(exn, read),
        // Their nested statements are visited by the walkers, through `child_seqs`.
        Stmt::Block { .. }
        | Stmt::Loop { .. }
        | Stmt::TryTable { .. }
        | Stmt::SourceLine(_)
        | Stmt::DataDrop { .. }
        | Stmt::ElemDrop { .. }
        | Stmt::Unreachable => {}
    }
}

fn count_reads(stmts: &[Stmt], vars: &BTreeMap<Var, usize>, reads: &mut [u32]) {
    Stmt::any(stmts, &mut |s| {
        stmt_vars(
            s,
            &mut |v| {
                if let Some(id) = vars.get(&v) {
                    reads[*id] += 1;
                }
            },
            &mut |_| {},
        );
        false
    });
}

fn collect_assigned(stmts: &[Stmt], out: &mut BTreeSet<Var>) {
    Stmt::any(stmts, &mut |s| {
        stmt_vars(s, &mut |_| {}, &mut |v| {
            out.insert(v);
        });
        false
    });
}

/// The emission order of the functions: imports, then the defined ones callees first.
/// The strongly connected components of the call graph come in that order from Tarjan's algorithm.
fn function_order(module: &Module, funcs: &[Func]) -> Vec<u32> {
    let nimp = module.imported_funcs.len();
    let n = funcs.len();
    let mut edges: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (i, f) in funcs.iter().enumerate() {
        Stmt::any(&f.body, &mut |s| {
            if let Stmt::Call { func, .. } = s {
                if (*func as usize) >= nimp {
                    edges[i].push(*func as usize - nimp);
                }
            }
            false
        });
    }
    // Iterative Tarjan.
    let mut index = vec![usize::MAX; n];
    let mut low = vec![0; n];
    let mut on_stack = vec![false; n];
    let mut stack = Vec::new();
    let mut order: Vec<u32> = (0..nimp as u32).collect();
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
        while let Some(&mut (v, ref mut ei)) = work.last_mut() {
            if *ei < edges[v].len() {
                let w = edges[v][*ei];
                *ei += 1;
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
            } else {
                work.pop();
                if let Some(&(parent, _)) = work.last() {
                    low[parent] = low[parent].min(low[v]);
                }
                if low[v] == index[v] {
                    let mut comp = Vec::new();
                    loop {
                        let w = stack.pop().unwrap();
                        on_stack[w] = false;
                        comp.push(w);
                        if w == v {
                            break;
                        }
                    }
                    comp.sort();
                    order.extend(comp.into_iter().map(|w| (w + nimp) as u32));
                }
            }
        }
    }
    order
}

/// The thresholds of [`licm`].
/// A hoisted load saves an index and a bounds test per iteration; a guard costs two compares.
const LICM_PARAMS: licm::Params = licm::Params {
    min_hoisted_with_stores: 1,
};

/// The functions as emitted: byte-scatter loops fused, then invariant loads hoisted.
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

pub use dewasm_backend::WASI_PREVIEW1_FUNCTIONS;

fn stmt_emits(stmt: &Stmt) -> bool {
    match stmt {
        Stmt::SourceLine(_) => false,
        Stmt::Block { label, body } | Stmt::Loop { label, body } => {
            label.referenced || body.iter().any(stmt_emits)
        }
        _ => true,
    }
}

#[cfg(test)]
mod units {
    use super::*;

    #[test]
    fn all_units_bundle() {
        let seeds: BTreeSet<String> = bundler().units().map(|u| u.id.clone()).collect();
        let bundle = runtime(&seeds).expect("bundle");
        assert!(bundle.contains("def rt_trap("));
    }

    /// The runtime name a unit references, mapped to the unit defining it.
    fn unit_of(name: &str) -> Option<String> {
        let id = if let Some(rest) = name.strip_prefix("rt_") {
            format!("rt/{rest}")
        } else {
            let rest = name.strip_prefix("wasi_")?;
            format!("wasi/{rest}")
        };
        bundler().has_unit(&id).then_some(id)
    }

    #[test]
    fn declared_requires_cover_references() {
        let re = regex::Regex::new(r"\b((?:rt|wasi)_[A-Za-z0-9_]+)").unwrap();
        for unit in bundler().units() {
            let declared: BTreeSet<&str> = unit.requires.iter().map(String::as_str).collect();
            let body: String = unit
                .body
                .lines()
                .filter(|l| !l.trim_start().starts_with('#'))
                .collect::<Vec<_>>()
                .join("\n");
            for cap in re.captures_iter(&body) {
                let Some(id) = unit_of(&cap[1]) else { continue };
                if id == unit.id || id.ends_with("/_prelude") {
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
    fn float_literals_read_back_in_jq_syntax() {
        assert_eq!(f64_literal(1.0f64.to_bits()), "1e0");
        assert_eq!(f64_literal((-0.0f64).to_bits()), "(0 * -1)");
        assert_eq!(f64_literal(f64::INFINITY.to_bits()), "infinite");
        assert_eq!(f64_literal((-2.5f64).to_bits()), "(-2.5e0)");
    }
}
