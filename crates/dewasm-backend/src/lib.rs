//! Backend trait and code emission utilities shared by all language backends.

pub mod extract;
pub mod flat;
pub mod fuse;
pub mod licm;
pub mod masking;
pub mod selfcall;

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use anyhow::{bail, Result};
use dewasm_core::feature::{Feature, UnsupportedError};
use dewasm_core::ir;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SupportStatus {
    Supported,
    Partial(&'static str),
    Unsupported,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    /// Emit a module that is instantiated with an imports object.
    /// It exposes its exports to the host language.
    Library,
    /// Emit a runnable program that sets up WASI and calls `_start`.
    Standalone,
}

/// How generated code gets its runtime.
/// Generated code always refers to the runtime by the relative name `Rt`.
/// A backend may use its own equivalent of that name.
/// Linkage only decides where that name is defined.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RuntimeLinkage {
    /// Nest the needed runtime units inside the generated module itself.
    /// The result is a single self-contained file, and multiple generated artifacts never collide.
    Embedded,
    /// Emit only an alias to a runtime defined elsewhere.
    /// That is a shared bundle in the same program, or a future runtime package/gem.
    Alias(String),
}

#[derive(Clone, Debug)]
pub struct GenOptions {
    pub mode: Mode,
    /// Class/package/module name for the generated code.
    /// It is also the stem of the returned [`OutputFile`]'s name.
    /// In `Library` mode the backend validates it against its own grammar.
    /// It then uses the name unchanged.
    /// In `Standalone` mode the internal name is fixed per backend (`Program`/`program_`).
    /// This option then only names the output file.
    pub module_name: String,
    pub runtime: RuntimeLinkage,
    /// Bundle the built-in WASI implementation as a fallback for `wasi_snapshot_preview1` imports.
    /// It serves the imports the embedder does not provide.
    /// Disable to keep generated libraries free of ambient authority.
    pub default_wasi: bool,
    /// Write data-segment bytes into a separate binary data file.
    /// The bytes are then not embedded as hexadecimal literals.
    /// When `Some`, the backend emits code that loads the data file.
    /// It also returns a second `OutputFile` carrying the blob.
    /// Only backends that declare support honor it; the CLI rejects it for the rest.
    /// A backend that ignores it keeps embedding.
    pub data_file: Option<DataFileConfig>,
    /// Name each generated function after the module's `name` section as well as its index.
    /// A function then reads as `_f12_sqlite3VdbeExec` in a stack trace or a profile.
    /// Off by default: the index alone keeps the output independent of a build's debug names.
    /// A backend composes the name with [`function_name_suffix`].
    pub function_names: bool,
}

/// What `function_names` adds after a generated function's index.
/// That is `_` and the module's name for `func_idx`, reduced to `[A-Za-z0-9_]`, at most 64 long.
/// Empty when the option is off or the `name` section does not name the function.
/// The index stays in front, so names are unique and valid whatever the section holds.
pub fn function_name_suffix(module: &ir::Module, func_idx: u32, function_names: bool) -> String {
    if !function_names {
        return String::new();
    }
    match module.func_names.get(&func_idx) {
        Some(name) => {
            let sanitized: String = name
                .chars()
                .take(64)
                .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
                .collect();
            format!("_{sanitized}")
        }
        None => String::new(),
    }
}

#[derive(Clone, Debug)]
pub struct DataFileConfig {
    /// The filename the generated program references relative to itself.
    /// The reference goes through, for example, `__dir__` or `//go:embed`.
    /// The matching data-file `OutputFile` carries this exact `name`.
    /// The CLI routes it to the requested path.
    pub data_file_name: String,
}

pub struct OutputFile {
    pub name: String,
    pub contents: Vec<u8>,
}

pub trait Backend {
    fn name(&self) -> &str;
    fn file_extension(&self) -> &str;
    fn generate(&self, module: &ir::Module, opts: &GenOptions) -> anyhow::Result<Vec<OutputFile>>;

    /// Declared support per feature.
    /// The specification harness accepts only skips attributed to features not marked `Supported`.
    /// Flipping a feature to `Supported` makes its skips hard failures.
    fn feature_status(&self, feature: Feature) -> SupportStatus {
        let _ = feature;
        SupportStatus::Unsupported
    }

    /// Whether the backend bundles a WASI Preview 1 runtime unit for `name`, such as `"fd_write"`.
    /// Feeds the generated support documents.
    fn has_wasi_p1(&self, name: &str) -> bool {
        let _ = name;
        false
    }
}

/// Reject any construct the shared IR now represents but `backend` has not declared `Supported`.
/// The rejection carries the same `UnsupportedError` attribution the core converter uses.
/// The core builder is independent of any backend and accepts every wasm-1.0-scoped construct.
/// A backend that has not implemented one of them yet must refuse it itself.
/// It refuses at conversion time, rather than mis-lowering it.
pub fn check_module_support(backend: &dyn Backend, module: &ir::Module) -> Result<()> {
    // `used` is a closure, so the usage scan (an IR walk for TableBulkOps) runs lazily.
    // It only runs for features the backend has *not* declared Supported.
    let require = |feature: Feature, used: &dyn Fn() -> bool, detail: &str| -> Result<()> {
        if backend.feature_status(feature) != SupportStatus::Supported && used() {
            return Err(UnsupportedError::new(feature, detail.to_string()).into());
        }
        Ok(())
    };
    require(
        Feature::ImportedGlobals,
        &|| !module.imported_globals.is_empty(),
        "imported global",
    )?;
    require(
        Feature::ImportedMemories,
        &|| module.imported_memory.is_some(),
        "imported memory",
    )?;
    require(
        Feature::ImportedTables,
        &|| !module.imported_tables.is_empty(),
        "imported table",
    )?;
    require(
        Feature::MultipleTables,
        &|| module.imported_tables.len() + module.tables.len() > 1,
        "more than one table",
    )?;
    require(
        Feature::TableBulkOps,
        &|| {
            module.elems.iter().any(|e| {
                !matches!(e.kind, ir::ElemKind::Active { .. })
                    || e.items.iter().any(|i| !matches!(i, ir::ElemItem::Func(_)))
            }) || module
                .funcs
                .iter()
                .any(|f| stmts_use_table_bulk_ops(&f.body))
        },
        "passive/declared element segment, ref.null element item, or table.init/copy/elem.drop",
    )?;
    require(
        Feature::ExceptionHandling,
        &|| module_uses_exception_handling(module),
        "tag, exnref value, or try_table/throw/throw_ref instruction",
    )?;
    require(
        Feature::TailCall,
        &|| module.funcs.iter().any(|f| stmts_use_tail_calls(&f.body)),
        "return_call/return_call_indirect instruction",
    )?;
    Ok(())
}

/// Whether `stmts` contains a tail call.
/// A backend implementing the proposal also needs this analysis.
/// It decides which functions its trampoline must split.
/// Same exhaustiveness contract as [`stmts_use_table_bulk_ops`].
pub fn stmts_use_tail_calls(stmts: &[ir::Stmt]) -> bool {
    ir::Stmt::any(stmts, &mut |stmt| match stmt {
        ir::Stmt::ReturnCall { .. } | ir::Stmt::ReturnCallIndirect { .. } => true,
        ir::Stmt::SourceLine(_)
        | ir::Stmt::Assign { .. }
        | ir::Stmt::LocalSet { .. }
        | ir::Stmt::GlobalSet { .. }
        | ir::Stmt::Store { .. }
        | ir::Stmt::Block { .. }
        | ir::Stmt::Loop { .. }
        | ir::Stmt::If { .. }
        | ir::Stmt::Br(_)
        | ir::Stmt::BrIf { .. }
        | ir::Stmt::BrTable { .. }
        | ir::Stmt::Return { .. }
        | ir::Stmt::Call { .. }
        | ir::Stmt::CallIndirect { .. }
        | ir::Stmt::MemoryGrow { .. }
        | ir::Stmt::MemoryCopy { .. }
        | ir::Stmt::MemoryFill { .. }
        | ir::Stmt::MemoryInit { .. }
        | ir::Stmt::DataDrop { .. }
        | ir::Stmt::TableInit { .. }
        | ir::Stmt::TableCopy { .. }
        | ir::Stmt::ElemDrop { .. }
        | ir::Stmt::TryTable { .. }
        | ir::Stmt::Throw { .. }
        | ir::Stmt::ThrowRef { .. }
        | ir::Stmt::Unreachable => false,
    })
}

/// Whether the module contains any exception-handling construct.
/// A construct is a tag, an `exnref`-typed value anywhere, or one of the proposal's instructions.
/// A tag counts whether defined or imported, which every tag export implies.
/// Same exhaustiveness contract as [`stmts_use_table_bulk_ops`].
fn module_uses_exception_handling(module: &ir::Module) -> bool {
    let exn = |ty: &ir::ValType| *ty == ir::ValType::ExnRef;
    !module.imported_tags.is_empty()
        || !module.tags.is_empty()
        || module
            .types
            .iter()
            .any(|t| t.params.iter().any(exn) || t.results.iter().any(exn))
        || module.imported_globals.iter().any(|g| exn(&g.ty))
        || module.globals.iter().any(|g| exn(&g.ty))
        || module.imported_tables.iter().any(|t| exn(&t.ty))
        || module.tables.iter().any(|t| exn(&t.ty))
        || module.funcs.iter().any(|f| {
            f.locals.iter().any(exn)
                || f.temps.iter().any(|t| exn(&t.ty))
                || stmts_use_exception_handling(&f.body)
        })
}

fn stmts_use_exception_handling(stmts: &[ir::Stmt]) -> bool {
    // Exhaustive on purpose (see `stmts_use_table_bulk_ops`).
    ir::Stmt::any(stmts, &mut |stmt| match stmt {
        ir::Stmt::TryTable { .. } | ir::Stmt::Throw { .. } | ir::Stmt::ThrowRef { .. } => true,
        ir::Stmt::SourceLine(_)
        | ir::Stmt::Assign { .. }
        | ir::Stmt::LocalSet { .. }
        | ir::Stmt::GlobalSet { .. }
        | ir::Stmt::Store { .. }
        | ir::Stmt::Block { .. }
        | ir::Stmt::Loop { .. }
        | ir::Stmt::If { .. }
        | ir::Stmt::Br(_)
        | ir::Stmt::BrIf { .. }
        | ir::Stmt::BrTable { .. }
        | ir::Stmt::Return { .. }
        | ir::Stmt::Call { .. }
        | ir::Stmt::CallIndirect { .. }
        | ir::Stmt::ReturnCall { .. }
        | ir::Stmt::ReturnCallIndirect { .. }
        | ir::Stmt::MemoryGrow { .. }
        | ir::Stmt::MemoryCopy { .. }
        | ir::Stmt::MemoryFill { .. }
        | ir::Stmt::MemoryInit { .. }
        | ir::Stmt::DataDrop { .. }
        | ir::Stmt::TableInit { .. }
        | ir::Stmt::TableCopy { .. }
        | ir::Stmt::ElemDrop { .. }
        | ir::Stmt::Unreachable => false,
    })
}

/// Reject a library-mode module name that does not fit `language`'s grammar.
/// `grammar` is the text form of the rule, quoted unchanged in the message.
/// An invalid name is a conversion-time error, never a silent transformation.
/// So the message must be enough to fix the command without reading the source.
pub fn module_name_error(language: &str, name: &str, grammar: &str) -> anyhow::Error {
    anyhow::anyhow!(
        "invalid {language} module name {name:?}: it must be {grammar}. \
         Pass a valid one with --module-name (the default is the input file stem), \
         or drop --module-name for --mode standalone, whose internal name is fixed."
    )
}

/// Whether `seg` is a non-empty identifier built from `first` and `rest`.
/// Its first character satisfies `first`, and its remaining ones satisfy `rest`.
/// Every backend's module-name grammar is built out of this shape.
pub fn is_ident(seg: &str, first: fn(char) -> bool, rest: fn(char) -> bool) -> bool {
    let mut chars = seg.chars();
    match chars.next() {
        Some(c) if first(c) => chars.all(rest),
        _ => false,
    }
}

/// The view a wasm comparison imposes on its operands.
/// The stored representation must be read in this view.
/// Only then does the target language's own operator answer the way wasm does.
/// Integer `eq`/`ne` and every float comparison impose none.
/// Equal bit patterns compare equal under either view.
/// The languages' float comparison already matches wasm, NaN included.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CompareOperands {
    Float,
    IntEq,
    Signed32,
    Signed64,
    Unsigned32,
    Unsigned64,
}

/// The comparison `op` performs, and the view its operands need.
/// The comparison is the operator spelling every target language shares.
/// It is `None` for any other binary operation.
/// Backends keep only the half that differs between them.
/// That is how to spell a view their representation does not already provide.
/// They do not each restate which `BinOp`s are comparisons.
pub fn comparison(op: ir::BinOp) -> Option<(&'static str, CompareOperands)> {
    use ir::BinOp::*;
    use CompareOperands::*;
    Some(match op {
        I32Eq | I64Eq => ("==", IntEq),
        I32Ne | I64Ne => ("!=", IntEq),
        F32Eq | F64Eq => ("==", Float),
        F32Ne | F64Ne => ("!=", Float),
        F32Lt | F64Lt => ("<", Float),
        F32Gt | F64Gt => (">", Float),
        F32Le | F64Le => ("<=", Float),
        F32Ge | F64Ge => (">=", Float),
        I32LtS => ("<", Signed32),
        I32GtS => (">", Signed32),
        I32LeS => ("<=", Signed32),
        I32GeS => (">=", Signed32),
        I64LtS => ("<", Signed64),
        I64GtS => (">", Signed64),
        I64LeS => ("<=", Signed64),
        I64GeS => (">=", Signed64),
        I32LtU => ("<", Unsigned32),
        I32GtU => (">", Unsigned32),
        I32LeU => ("<=", Unsigned32),
        I32GeU => (">=", Unsigned32),
        I64LtU => ("<", Unsigned64),
        I64GtU => (">", Unsigned64),
        I64LeU => ("<=", Unsigned64),
        I64GeU => (">=", Unsigned64),
        _ => return None,
    })
}

/// The operator and the signed view for a backend of one shape.
/// Its integers are stored masked-unsigned.
/// Its native float comparison already answers wasm's way, NaN included.
/// The result pairs the operator from [`comparison`] with a runtime helper (`s32`/`s64`).
/// The operands must go through that helper.
/// The helper is `None` wherever the stored representation already compares correctly.
pub fn signed_view_rel_op(op: ir::BinOp) -> Option<(&'static str, Option<&'static str>)> {
    let (r, operands) = comparison(op)?;
    Some((
        r,
        match operands {
            CompareOperands::Signed32 => Some("s32"),
            CompareOperands::Signed64 => Some("s64"),
            _ => None,
        },
    ))
}

/// Whether `e` is a comparison or an `eqz`.
/// A backend's `cond` renders these wasm expressions as a native boolean.
/// It does not render them as a `!= 0` test of a materialized 0/1.
/// So a consumer can take that boolean directly.
pub fn is_boolean(e: &ir::Expr) -> bool {
    match e {
        ir::Expr::Un(ir::UnOp::I32Eqz | ir::UnOp::I64Eqz, _) => true,
        ir::Expr::Bin(op, ..) => comparison(*op).is_some(),
        _ => false,
    }
}

/// Runs of adjacent locals sharing `key`, each as long as possible, as index ranges into `locals`.
/// This grouping lets a run be initialized in one statement.
/// What a run is worth sharing differs per language (a rendered default value, a type name).
/// So the caller supplies `key` and renders each range itself.
pub fn local_runs<K: PartialEq>(
    locals: &[ir::ValType],
    mut key: impl FnMut(ir::ValType) -> K,
) -> Vec<std::ops::Range<usize>> {
    let mut runs = Vec::new();
    let mut start = 0;
    while start < locals.len() {
        let k = key(locals[start]);
        let mut end = start + 1;
        while end < locals.len() && key(locals[end]) == k {
            end += 1;
        }
        runs.push(start..end);
        start = end;
    }
    runs
}

/// Whether `stmts` unconditionally leaves the current dispatch state.
/// A transition appended after it would then be unreachable.
/// A flat lowering appends a frame's exit transition on the way out.
/// For a body already ending in a `br`, `return` or `unreachable`, that copy is dead.
/// Deliberately conservative.
/// Answering `false` only re-emits the transition that used to be there unconditionally.
pub fn terminates(stmts: &[ir::Stmt]) -> bool {
    let Some(last) = stmts
        .iter()
        .rev()
        .find(|s| !matches!(s, ir::Stmt::SourceLine(_)))
    else {
        return false;
    };
    match last {
        ir::Stmt::Br(_) | ir::Stmt::Return { .. } | ir::Stmt::Unreachable => true,
        // Neither arm falling through means the `if` itself does not.
        ir::Stmt::If { then, els, .. } => !els.is_empty() && terminates(then) && terminates(els),
        _ => false,
    }
}

/// The runtime-unit name for `op`'s memory read (`i32_load8_u`, …).
/// The Go, Java, and Perl units spell it this way.
/// Shared because the unit names are: a backend that renames one renames the unit, not this table.
/// Ruby and Python use the coded names ([`load_code`]).
/// Bash keeps its own copy, which deliberately routes float loads to the integer units.
pub fn load_method(op: ir::LoadOp) -> &'static str {
    use ir::LoadOp::*;
    match op {
        I32Load => "i32_load",
        I64Load => "i64_load",
        F32Load => "f32_load",
        F64Load => "f64_load",
        I32Load8S => "i32_load8_s",
        I32Load8U => "i32_load8_u",
        I32Load16S => "i32_load16_s",
        I32Load16U => "i32_load16_u",
        I64Load8S => "i64_load8_s",
        I64Load8U => "i64_load8_u",
        I64Load16S => "i64_load16_s",
        I64Load16U => "i64_load16_u",
        I64Load32S => "i64_load32_s",
        I64Load32U => "i64_load32_u",
    }
}

/// The runtime-unit name for `op`'s memory write, the [`load_method`] counterpart.
pub fn store_method(op: ir::StoreOp) -> &'static str {
    use ir::StoreOp::*;
    match op {
        I32Store => "i32_store",
        I64Store => "i64_store",
        F32Store => "f32_store",
        F64Store => "f64_store",
        I32Store8 => "i32_store8",
        I32Store16 => "i32_store16",
        I64Store8 => "i64_store8",
        I64Store16 => "i64_store16",
        I64Store32 => "i64_store32",
    }
}

/// The runtime-unit name for `op`'s memory read as the Ruby and Python units spell it.
/// It is built from these parts:
/// - `[iuf]` value kind (`u` marks a zero-extending narrow load);
/// - `[bhwd]` value width (8/16/32/64 bits);
/// - `l`;
/// - then the memory width for a narrow load.
///
/// The backends' `mem_call` appends `o` (static-offset form) or `a` (wrapping-add form).
/// That reaches a unit's two-argument twins.
/// Memory call sites dominate a converted artifact's source (443k sites on `merman`).
/// So these names spend one character per distinction.
/// The units named after the operation stay for the other backends ([`load_method`]).
pub fn load_code(op: ir::LoadOp) -> &'static str {
    use ir::LoadOp::*;
    match op {
        I32Load => "iwl",
        I64Load => "idl",
        F32Load => "fwl",
        F64Load => "fdl",
        I32Load8S => "iwlb",
        I32Load8U => "uwlb",
        I32Load16S => "iwlh",
        I32Load16U => "uwlh",
        I64Load8S => "idlb",
        I64Load8U => "udlb",
        I64Load16S => "idlh",
        I64Load16U => "udlh",
        I64Load32S => "idlw",
        I64Load32U => "udlw",
    }
}

/// The runtime-unit name for `op`'s memory write in the coded scheme.
/// It is the [`load_code`] counterpart, with `s` in place of `l`.
/// Stores have no signedness, so the first character is always the type's own.
pub fn store_code(op: ir::StoreOp) -> &'static str {
    use ir::StoreOp::*;
    match op {
        I32Store => "iws",
        I64Store => "ids",
        F32Store => "fws",
        F64Store => "fds",
        I32Store8 => "iwsb",
        I32Store16 => "iwsh",
        I64Store8 => "idsb",
        I64Store16 => "idsh",
        I64Store32 => "idsw",
    }
}

/// The wasm spelling of a value type.
/// The backends whose type keys and diagnostics use it unchanged are Ruby, Python, and Perl.
/// The identifier-named backends keep their own tables.
/// Bash keeps a local copy, so its exception-handling arm can stay a loud refusal.
/// Only the backend's own artifacts ever read these, so the spelling is free.
/// Sharing it keeps the three copies from drifting.
pub fn val_name(ty: ir::ValType) -> &'static str {
    match ty {
        ir::ValType::I32 => "i32",
        ir::ValType::I64 => "i64",
        ir::ValType::F32 => "f32",
        ir::ValType::F64 => "f64",
        ir::ValType::FuncRef => "funcref",
        ir::ValType::ExnRef => "exnref",
    }
}

/// The default (zero) value of a value type.
/// The reference types take the language's own null literal.
/// The numeric spellings are shared by every dynamically-typed backend; only the null differs.
pub fn default_value(ty: ir::ValType, null: &'static str) -> &'static str {
    match ty {
        ir::ValType::I32 | ir::ValType::I64 => "0",
        ir::ValType::F32 | ir::ValType::F64 => "0.0",
        ir::ValType::FuncRef | ir::ValType::ExnRef => null,
    }
}

/// A structural key for a function type, for example `i32,i64->f32`.
/// It has the form `params->results`, each value type spelled by `name_of`.
/// `call_indirect` compares types structurally.
/// A table can be shared between separately generated artifacts.
/// So the runtime type tag must not be a module-local index: those disagree across modules.
/// A table is only ever shared between artifacts of *one* backend.
/// So the spelling only has to be self-consistent per backend.
/// That is why `name_of` stays the caller's.
pub fn type_key(ty: &ir::FuncType, name_of: fn(ir::ValType) -> &'static str) -> String {
    let names = |tys: &[ir::ValType]| {
        tys.iter()
            .map(|t| name_of(*t))
            .collect::<Vec<_>>()
            .join(",")
    };
    format!("{}->{}", names(&ty.params), names(&ty.results))
}

/// `data` as lower-case hexadecimal, two digits per byte.
/// This is the payload every backend's embedded data-segment literal wraps.
/// The wrappers are `pack("H*")`, `bytes.fromhex`, and `Rt.unhex`.
/// Written without a per-byte `format!`: a real app's segments run to megabytes.
/// CPython's segments alone would cost tens of millions of allocations.
pub fn hex_string(data: &[u8]) -> String {
    const DIGITS: [u8; 16] = *b"0123456789abcdef";
    let mut out = String::with_capacity(data.len() * 2);
    for b in data {
        out.push(DIGITS[(b >> 4) as usize] as char);
        out.push(DIGITS[(b & 0xf) as usize] as char);
    }
    out
}

/// `hex_string(data)` split into double-quoted literals of at most `chunk` hexadecimal digits each.
/// The literals are separated by spaces.
pub fn hex_literals(data: &[u8], chunk: usize) -> String {
    assert!(
        chunk > 0 && chunk.is_multiple_of(2),
        "chunk must be a positive even number of hex digits"
    );
    let hex = hex_string(data);
    let mut out = String::with_capacity(hex.len() + 3 * hex.len().div_ceil(chunk) + 2);
    let mut rest = hex.as_str();
    loop {
        let (head, tail) = rest.split_at(rest.len().min(chunk));
        out.push('"');
        out.push_str(head);
        out.push('"');
        if tail.is_empty() {
            return out;
        }
        out.push(' ');
        rest = tail;
    }
}

/// WASI import module names a bundled runtime answers for.
/// `wasi_unstable` (snapshot 0) shares WASI Preview 1's ABI for everything implemented here.
/// The exception is `fd_seek`'s `whence` encoding.
/// So a snapshot 0 module that actually seeks may misbehave.
/// This is accepted until snapshot 0 gets its own units.
pub const WASI_MODULES: &[&str] = &["wasi_snapshot_preview1", "wasi_unstable"];

pub fn is_wasi_module(name: &str) -> bool {
    WASI_MODULES.contains(&name)
}

/// Whether `module` carries [`ir::Stmt::SourceLine`] markers, which `--dwarf-line` adds.
/// A standalone main then prints a trap's frames at the source positions of their markers.
/// Without markers, its output stays the same as before that trace existed.
pub fn has_source_lines(module: &ir::Module) -> bool {
    !module.debug_files.is_empty()
}

/// Whether the generated artifact carries the built-in WASI as an import fallback.
/// If so, it takes the backend's arguments/environment/preopens entry points.
/// Its standalone main then parses `--dir`.
/// True when `default_wasi` is on and `bundler` has a unit for at least one imported WASI function.
pub fn wasi_bundled(module: &ir::Module, default_wasi: bool, bundler: &RuntimeBundler) -> bool {
    default_wasi
        && module
            .imported_funcs
            .iter()
            .any(|f| is_wasi_module(&f.module) && bundler.has_unit(&format!("wasi/{}", f.name)))
}

fn stmts_use_table_bulk_ops(stmts: &[ir::Stmt]) -> bool {
    // Exhaustive on purpose: a future Stmt variant must be classified here as a compile error.
    // It must not default to "no bulk table op".
    // That default would let an Unsupported backend mis-lower.
    // It would not reject the construct at conversion time.
    ir::Stmt::any(stmts, &mut |stmt| match stmt {
        ir::Stmt::TableInit { .. } | ir::Stmt::TableCopy { .. } | ir::Stmt::ElemDrop { .. } => true,
        ir::Stmt::SourceLine(_)
        | ir::Stmt::Assign { .. }
        | ir::Stmt::LocalSet { .. }
        | ir::Stmt::GlobalSet { .. }
        | ir::Stmt::Store { .. }
        | ir::Stmt::Block { .. }
        | ir::Stmt::Loop { .. }
        | ir::Stmt::If { .. }
        | ir::Stmt::TryTable { .. }
        | ir::Stmt::Br(_)
        | ir::Stmt::BrIf { .. }
        | ir::Stmt::BrTable { .. }
        | ir::Stmt::Return { .. }
        | ir::Stmt::Call { .. }
        | ir::Stmt::CallIndirect { .. }
        | ir::Stmt::ReturnCall { .. }
        | ir::Stmt::ReturnCallIndirect { .. }
        | ir::Stmt::MemoryGrow { .. }
        | ir::Stmt::MemoryCopy { .. }
        | ir::Stmt::MemoryFill { .. }
        | ir::Stmt::MemoryInit { .. }
        | ir::Stmt::DataDrop { .. }
        | ir::Stmt::Throw { .. }
        | ir::Stmt::ThrowRef { .. }
        | ir::Stmt::Unreachable => false,
    })
}

/// The full WASI Preview 1 surface, for the generated support documents.
/// Which of these a backend implements is derived from its runtime units.
/// The test is `bundler().has_unit("wasi/<name>")`.
/// The `bool` marks whether the function is in scope.
/// It is `false` for the out-of-scope surface (sockets, `proc_raise`).
/// No toolchain output exercises that surface, and even Wasmtime leaves it unimplemented.
pub const WASI_PREVIEW1_FUNCTIONS: &[(&str, bool)] = &[
    ("args_get", true),
    ("args_sizes_get", true),
    ("environ_get", true),
    ("environ_sizes_get", true),
    ("clock_res_get", true),
    ("clock_time_get", true),
    ("fd_advise", true),
    ("fd_allocate", true),
    ("fd_close", true),
    ("fd_datasync", true),
    ("fd_fdstat_get", true),
    ("fd_fdstat_set_flags", true),
    ("fd_fdstat_set_rights", true),
    ("fd_filestat_get", true),
    ("fd_filestat_set_size", true),
    ("fd_filestat_set_times", true),
    ("fd_pread", true),
    ("fd_prestat_get", true),
    ("fd_prestat_dir_name", true),
    ("fd_pwrite", true),
    ("fd_read", true),
    ("fd_readdir", true),
    ("fd_renumber", true),
    ("fd_seek", true),
    ("fd_sync", true),
    ("fd_tell", true),
    ("fd_write", true),
    ("path_create_directory", true),
    ("path_filestat_get", true),
    ("path_filestat_set_times", true),
    ("path_link", true),
    ("path_open", true),
    ("path_readlink", true),
    ("path_remove_directory", true),
    ("path_rename", true),
    ("path_symlink", true),
    ("path_unlink_file", true),
    ("poll_oneoff", true),
    ("proc_exit", true),
    ("proc_raise", false),
    ("random_get", true),
    ("sched_yield", true),
    ("sock_accept", false),
    ("sock_recv", false),
    ("sock_send", false),
    ("sock_shutdown", false),
];

/// One runtime unit: a single method (or a scope prelude that cannot be split).
/// Its dependencies are declared in `<comment> requires:` header lines.
pub struct RuntimeUnit {
    pub id: String,
    pub requires: Vec<String>,
    pub body: String,
}

/// A named scope units can live in (for example a class nested in the runtime module).
/// `prefix` is the unit-id path segment.
/// `open`/`close` wrap the scope's units; the root scope uses empty wrappers.
pub struct RuntimeScope {
    pub prefix: &'static str,
    pub open: &'static str,
    pub close: &'static str,
    /// Unit implicitly required by every unit of this scope (the class's structure, constants).
    /// It is also force-included for the root scope.
    pub prelude: Option<&'static str>,
}

/// A scope member rendered from the bundle's own contents (which units it carries).
/// It is not written as a unit.
/// It serves a member a fixed unit source cannot express.
/// That is because such a member's body has to name the units that ended up in the bundle.
pub type ScopeMember = fn(&BTreeSet<String>) -> String;

/// Resolves `requires:` closures over runtime units and emits the bundle.
/// The bundle is grouped by scope in declaration order.
/// It is deterministically sorted within a scope.
/// It is the same for every language.
/// Syntax comes from the scopes and the caller-provided wrapper around the whole bundle.
pub struct RuntimeBundler {
    scopes: Vec<RuntimeScope>,
    units: BTreeMap<String, RuntimeUnit>,
    members: BTreeMap<&'static str, ScopeMember>,
    indent_str: &'static str,
    unit_indent: usize,
}

impl RuntimeBundler {
    /// `indent_str` is one indentation level of the emitted bundle.
    /// `unit_indent` is the width of one indentation level *in the unit sources*.
    /// So their own indentation can be re-emitted in `indent_str`.
    /// 0 leaves body lines exactly as written.
    pub fn new(
        comment_prefix: &str,
        indent_str: &'static str,
        unit_indent: usize,
        scopes: Vec<RuntimeScope>,
        sources: &[(&str, &str)],
    ) -> Result<Self> {
        let requires_marker = format!("{comment_prefix} requires:");
        let mut units = BTreeMap::new();
        for (id, source) in sources {
            let mut requires = Vec::new();
            let mut body_lines = Vec::new();
            let mut in_header = true;
            for line in source.lines() {
                if in_header {
                    if let Some(rest) = line.strip_prefix(&requires_marker) {
                        for dep in rest.split(',') {
                            let dep = dep.trim();
                            if !dep.is_empty() {
                                requires.push(dep.to_string());
                            }
                        }
                        continue;
                    }
                    if line.trim().is_empty() {
                        continue;
                    }
                    in_header = false;
                }
                body_lines.push(line);
            }
            while body_lines.last().is_some_and(|l| l.trim().is_empty()) {
                body_lines.pop();
            }
            let unit = RuntimeUnit {
                id: id.to_string(),
                requires,
                body: body_lines.join("\n"),
            };
            if units.insert(unit.id.clone(), unit).is_some() {
                bail!("duplicate runtime unit {id}");
            }
        }
        let bundler = RuntimeBundler {
            scopes,
            units,
            members: BTreeMap::new(),
            indent_str,
            unit_indent,
        };
        for unit in bundler.units.values() {
            for dep in &unit.requires {
                if !bundler.units.contains_key(dep) {
                    bail!("unit {} requires unknown unit {dep}", unit.id);
                }
            }
            bundler.scope_of(&unit.id)?;
        }
        Ok(bundler)
    }

    fn scope_of(&self, id: &str) -> Result<&RuntimeScope> {
        let prefix = id.split('/').next().unwrap_or("");
        self.scopes
            .iter()
            .find(|s| s.prefix == prefix)
            .ok_or_else(|| anyhow::anyhow!("unit {id} has unknown scope {prefix}"))
    }

    /// Attach a [`ScopeMember`] to the scope `prefix`.
    /// It is emitted after that scope's units whenever the bundle carries any.
    pub fn with_scope_member(mut self, prefix: &'static str, render: ScopeMember) -> Result<Self> {
        if !self.scopes.iter().any(|s| s.prefix == prefix) {
            bail!("scope member for unknown scope {prefix}");
        }
        self.members.insert(prefix, render);
        Ok(self)
    }

    pub fn has_unit(&self, id: &str) -> bool {
        self.units.contains_key(id)
    }

    pub fn units(&self) -> impl Iterator<Item = &RuntimeUnit> {
        self.units.values()
    }

    /// Compute the dependency closure of `seeds`.
    /// The closure includes scope preludes and the root scope's prelude.
    pub fn closure(&self, seeds: &BTreeSet<String>) -> Result<BTreeSet<String>> {
        let mut closure = BTreeSet::new();
        let mut queue: VecDeque<String> = seeds.iter().cloned().collect();
        if let Some(root_prelude) = self.scopes.first().and_then(|s| s.prelude) {
            queue.push_back(root_prelude.to_string());
        }
        while let Some(id) = queue.pop_front() {
            let unit = self
                .units
                .get(&id)
                .ok_or_else(|| anyhow::anyhow!("unknown runtime unit {id}"))?;
            if !closure.insert(id.clone()) {
                continue;
            }
            for dep in &unit.requires {
                queue.push_back(dep.clone());
            }
            if let Some(prelude) = self.scope_of(&id)?.prelude {
                queue.push_back(prelude.to_string());
            }
        }
        Ok(closure)
    }

    /// Emit the bundle for `seeds`' closure.
    /// `base_indent` is the indentation level of the bundle's root-scope members.
    /// The caller wraps the result in the runtime module/namespace itself.
    pub fn bundle(&self, seeds: &BTreeSet<String>, base_indent: usize) -> Result<String> {
        let closure = self.closure(seeds)?;
        let mut out = String::new();
        for scope in &self.scopes {
            let mut ids: Vec<&String> = closure
                .iter()
                .filter(|id| id.split('/').next() == Some(scope.prefix))
                .collect();
            if ids.is_empty() {
                continue;
            }
            // Prelude first, the rest in sorted order.
            ids.sort_by_key(|id| (Some(id.as_str()) != scope.prelude, id.as_str()));
            let (open, body_indent) = if scope.open.is_empty() {
                ("", base_indent)
            } else {
                (scope.open, base_indent + 1)
            };
            if !open.is_empty() {
                if !out.is_empty() {
                    out.push('\n');
                }
                self.push_line(&mut out, base_indent, open);
            }
            let mut first = open.is_empty() && out.is_empty();
            for id in ids {
                if !first {
                    out.push('\n');
                }
                first = false;
                for line in self.units[id.as_str()].body.lines() {
                    self.push_line(&mut out, body_indent, line);
                }
            }
            if let Some(render) = self.members.get(scope.prefix) {
                out.push('\n');
                for line in render(&closure).lines() {
                    self.push_line(&mut out, body_indent, line);
                }
            }
            if !scope.close.is_empty() {
                self.push_line(&mut out, base_indent, scope.close);
            }
        }
        Ok(out)
    }

    pub fn bundle_all(&self, base_indent: usize) -> Result<String> {
        let seeds: BTreeSet<String> = self.units.keys().cloned().collect();
        self.bundle(&seeds, base_indent)
    }

    /// Emit one line at `indent` levels.
    /// A unit source uses spaces for indentation, `unit_indent` per level.
    /// Each such leading run becomes one `indent_str` here.
    /// So the bundle carries the caller's indentation style throughout.
    /// It does not mix that style with the sources'.
    /// Spaces beyond the last whole run are kept as spaces.
    /// Such spaces come from an indentation that is not a multiple of `unit_indent`.
    /// An aligned continuation is an example.
    fn push_line(&self, out: &mut String, indent: usize, line: &str) {
        if line.trim().is_empty() {
            out.push('\n');
            return;
        }
        let (levels, spaces, rest) = match self.unit_indent {
            0 => (0, 0, line),
            width => {
                let rest = line.trim_start_matches(' ');
                let leading = line.len() - rest.len();
                (leading / width, leading % width, rest)
            }
        };
        for _ in 0..indent + levels {
            out.push_str(self.indent_str);
        }
        for _ in 0..spaces {
            out.push(' ');
        }
        out.push_str(rest);
        out.push('\n');
    }
}

/// Indentation-aware line writer.
pub struct CodeWriter {
    buf: String,
    indent: usize,
    indent_str: &'static str,
    line_prefix: Option<LinePrefix>,
    /// The last line written by [`CodeWriter::marker_line`].
    last_marker: Option<String>,
}

/// Text that [`CodeWriter::line`] puts after the indentation, such as a Go `/*line*/` directive.
pub struct LinePrefix {
    pub text: String,
    /// Whether a line, without its indentation, takes the text.
    pub wanted: fn(&str) -> bool,
    /// The next line takes no text, empty or not.
    pub skip_next: bool,
}

impl CodeWriter {
    pub fn new(indent_str: &'static str) -> Self {
        CodeWriter {
            buf: String::new(),
            indent: 0,
            indent_str,
            line_prefix: None,
            last_marker: None,
        }
    }

    pub fn line(&mut self, s: impl AsRef<str>) {
        let s = s.as_ref();
        let prefix = match &mut self.line_prefix {
            Some(p) if p.skip_next => {
                p.skip_next = false;
                None
            }
            Some(p) if !s.is_empty() && (p.wanted)(s) => Some(p.text.as_str()),
            _ => None,
        };
        if s.is_empty() {
            self.buf.push('\n');
            return;
        }
        for _ in 0..self.indent {
            self.buf.push_str(self.indent_str);
        }
        if let Some(prefix) = prefix {
            self.buf.push_str(prefix);
        }
        self.buf.push_str(s);
        self.buf.push('\n');
    }

    /// Put `prefix` into the later lines it wants, or stop with `None`.
    /// `raw` text takes no prefix and does not count as the next line.
    pub fn set_line_prefix(&mut self, prefix: Option<LinePrefix>) {
        self.line_prefix = prefix;
    }

    /// Write a source-line marker, which [`CodeWriter::last_marker`] then returns.
    /// A backend that splits a function across writers restates it at the start of each.
    pub fn marker_line(&mut self, s: String) {
        self.line(&s);
        self.last_marker = Some(s);
    }

    pub fn last_marker(&self) -> Option<&str> {
        self.last_marker.as_deref()
    }

    pub fn raw(&mut self, s: impl AsRef<str>) {
        self.buf.push_str(s.as_ref());
    }

    pub fn indent(&mut self) {
        self.indent += 1;
    }

    pub fn dedent(&mut self) {
        self.indent -= 1;
    }

    pub fn block(
        &mut self,
        open: impl AsRef<str>,
        close: impl AsRef<str>,
        f: impl FnOnce(&mut Self),
    ) {
        self.line(open);
        self.indent();
        f(self);
        self.dedent();
        self.line(close);
    }

    pub fn finish(self) -> String {
        self.buf
    }
}

#[cfg(test)]
mod tests {
    use super::hex_literals;

    #[test]
    fn hex_literals_splits_on_chunk_boundaries() {
        assert_eq!(hex_literals(&[], 4), "\"\"");
        assert_eq!(hex_literals(&[0x01, 0x02], 4), "\"0102\"");
        assert_eq!(hex_literals(&[0x01, 0x02, 0x03], 4), "\"0102\" \"03\"");
        assert_eq!(
            hex_literals(&[0x01, 0x02, 0x03, 0x04], 4),
            "\"0102\" \"0304\""
        );
    }
}
