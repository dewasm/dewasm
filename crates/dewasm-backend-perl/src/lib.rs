//! Perl backend: translates dewasm IR into a Perl package (plus a small bundled runtime).
//!
//! Lowering conventions:
//! - i32/i64 are masked-unsigned Perl integers (IV/UV).
//!   Signed views via `Rt::s32`/`Rt::s64` appear only where an instruction needs them.
//!   A site's own result mask is skipped where the shared mask analysis allows it.
//!   The analysis runs on `IntModel::Perl`, which keeps every exposed value an exact integer.
//!   Some operations have intermediates beyond the NV-exact range.
//!   These are i32 `mul`, all i64 `add`/`sub`/`mul`, `div`/`rem`, and `shr_s`.
//!   Their runtime helpers use tightly-scoped `use integer` blocks.
//!   Otherwise they use the exact unsigned-division form.
//! - f32/f64 are native NVs.
//!   `add`/`sub`/`mul` are inlined as native arithmetic plus a pack round-trip.
//!   The runtime helpers are the fallback for the results the inline form cannot finish.
//!   Those are exact zero for f64, and zero, NaN, and infinity for f32.
//!   f32 results are re-rounded with `Rt::f32`.
//!   It handles the pack-'f' overflow boundary in software.
//!   NaN bit paths go through software bit conversion.
//!   Division goes through `Rt::fdiv` because Perl dies on `x / 0.0`.
//! - Control flow lowers to Perl's native labeled blocks.
//!   `Block` becomes `Ln: { ... }`, and `Loop` becomes `Ln: while (1) { ... last Ln; }`.
//!   Every `br` is a direct `last Ln`/`next Ln`.
//!   `last`/`next` escape any outer labeled frame at arbitrary depth.
//!   So the flag-variable chains Ruby and Python need do not exist here.
//! - The call-stack limit is an explicit depth counter (`local $Rt::DEPTH`).
//!   This is because unbounded Perl recursion only stops at the OOM killer.
//!
//! The runtime is composed from per-method units in `Rt`-rooted packages.
//! Those packages are `Rt`, `Rt::Memory`, `Rt::Table`, and `Rt::Global`.
//! Perl package names are absolute.
//! So `Embedded` linkage namespaces the whole runtime under the generated package (`Foo::Rt`).
//! It does so by rewriting the `Rt::` prefix at bundle time.
//! `Alias` linkage keeps the shared top-level `Rt` (the specification harness).

use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::sync::OnceLock;

use anyhow::Result;
use dewasm_backend::masking::{
    fold_and_chain, shift_width, un_operand_context, Elision, IntModel, MaskContext, ShiftCountMode,
};
use dewasm_backend::{
    check_module_support, has_source_lines, hex_string, is_boolean, is_ident, is_wasi_module,
    local_runs, module_name_error, signed_view_rel_op, stmts_use_tail_calls, type_key,
    wasi_bundled, Backend, CodeWriter, GenOptions, Mode, OutputFile, RuntimeBundler,
    RuntimeLinkage, RuntimeScope, SupportStatus,
};
use dewasm_core::feature::Feature;
use dewasm_core::ir::{
    BinOp, BrTarget, CatchClause, ElemItem, ElemKind, ExportKind, Expr, Func, LoadOp, Module, Stmt,
    StoreOp, Temp, UnOp, ValType,
};

include!(concat!(env!("OUT_DIR"), "/units.rs"));

/// The runtime unit bundler for Perl (see `crates/dewasm-backend-perl/units/`).
pub fn bundler() -> &'static RuntimeBundler {
    static BUNDLER: OnceLock<RuntimeBundler> = OnceLock::new();
    BUNDLER.get_or_init(|| {
        RuntimeBundler::new(
            "#",
            "\t",
            4,
            vec![
                RuntimeScope {
                    prefix: "rt",
                    open: "package Rt;",
                    close: "",
                    prelude: Some("rt/_package"),
                },
                RuntimeScope {
                    prefix: "memory",
                    open: "package Rt::Memory;",
                    close: "",
                    prelude: Some("memory/_package"),
                },
                RuntimeScope {
                    prefix: "table",
                    open: "package Rt::Table;",
                    close: "",
                    prelude: Some("table/_package"),
                },
                RuntimeScope {
                    prefix: "global",
                    open: "package Rt::Global;",
                    close: "",
                    prelude: Some("global/_package"),
                },
                RuntimeScope {
                    prefix: "wasi",
                    open: "package Rt::WASI;",
                    close: "",
                    prelude: Some("wasi/_package"),
                },
            ],
            UNIT_SOURCES,
        )
        .expect("runtime units are well-formed")
    })
}

/// Emit a shared runtime (`package Rt;` and friends) for the closure of `seeds`.
/// Generated packages then use `RuntimeLinkage::Alias("Rt")`.
/// The bundle ends by switching back to `package main;`.
pub fn shared_runtime(seeds: &BTreeSet<String>) -> Result<String> {
    Ok(format!("{}package main;\n", bundler().bundle(seeds, 0)?))
}

/// Locate a `perl` interpreter (>= 5.26, 64-bit IVs and doubles) able to run generated scripts.
/// Honors `$DEWASM_PERL`, then `perl`.
/// A missing or unsuitable interpreter is a loud failure at the call site, not here.
/// This only reports what qualifies.
pub fn find_perl() -> Option<std::path::PathBuf> {
    static PERL: OnceLock<Option<std::path::PathBuf>> = OnceLock::new();
    PERL.get_or_init(find_perl_uncached).clone()
}

/// The probe behind [`find_perl`], memoized there: it spawns a process per candidate per call.
/// Memoizing is sound because the interpreter cannot change under a running process.
fn find_perl_uncached() -> Option<std::path::PathBuf> {
    use std::path::PathBuf;
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(env) = std::env::var("DEWASM_PERL") {
        candidates.push(PathBuf::from(env));
    }
    candidates.push(PathBuf::from("perl"));
    for candidate in candidates {
        let Ok(out) = std::process::Command::new(&candidate)
            .args([
                "-MConfig",
                "-e",
                "print(($] >= 5.026 && $Config{ivsize} == 8 && $Config{nvsize} == 8) ? 1 : 0)",
            ])
            .output()
        else {
            continue;
        };
        if out.status.success() && String::from_utf8_lossy(&out.stdout).trim() == "1" {
            return Some(candidate);
        }
    }
    None
}

/// Returns the package source and the set of runtime units it needs.
/// For `Embedded`, those units are already bundled inside.
pub fn generate_package_with_units(
    module: &Module,
    package_name: &str,
    linkage: &RuntimeLinkage,
    default_wasi: bool,
) -> Result<(String, BTreeSet<String>)> {
    generate_package_inner(
        module,
        package_name,
        linkage,
        default_wasi,
        &BTreeSet::new(),
        None,
        false,
    )
}

fn generate_package_inner(
    module: &Module,
    package_name: &str,
    linkage: &RuntimeLinkage,
    default_wasi: bool,
    extra_seeds: &BTreeSet<String>,
    data_file: Option<&str>,
    function_names: bool,
) -> Result<(String, BTreeSet<String>)> {
    check_module_support(&PerlBackend, module)?;
    // Prefix sums: `data_offsets[i]` is where segment `i` begins.
    // The offset is into the concatenated data-file blob.
    // Only consulted when the data goes in a separate file.
    let mut data_offsets = Vec::with_capacity(module.datas.len());
    let mut acc = 0usize;
    for data in &module.datas {
        data_offsets.push(acc);
        acc += data.data.len();
    }
    let rt_name = match linkage {
        RuntimeLinkage::Embedded => format!("{package_name}::Rt"),
        RuntimeLinkage::Alias(_) => "Rt".to_string(),
    };
    let tail_callers: BTreeSet<u32> = module
        .funcs
        .iter()
        .enumerate()
        .filter(|(_, f)| stmts_use_tail_calls(&f.body))
        .map(|(i, _)| module.num_imported_funcs() + i as u32)
        .collect();
    let gen = Gen {
        module,
        default_wasi,
        function_names,
        uses: RefCell::new(extra_seeds.clone()),
        tail_callers,
        data_file: data_file.map(str::to_string),
        data_offsets,
        rt_name,
        eval_barriers: RefCell::new(Vec::new()),
        float_temp_used: Cell::new(false),
        float_pair_height: Cell::new(0),
        mem_ref_used: Cell::new(false),
        mem_load_addr_used: Cell::new(false),
        mem_store_addr_used: Cell::new(false),
        mem_store_value_used: Cell::new(false),
    };
    let mut wb = CodeWriter::new("\t");
    gen.package(&mut wb, package_name);
    let body = wb.finish();
    let uses = gen.uses.into_inner();

    let mut out = String::new();
    match linkage {
        RuntimeLinkage::Embedded => {
            if !uses.is_empty() {
                let bundle = bundler().bundle(&uses, 0)?;
                // Namespace the runtime under the generated package.
                // `Rt::` references (calls, class-name strings) move under `<pkg>::Rt`.
                // So does the scope-opening `package Rt;`.
                let bundle = bundle
                    .replace("Rt::", &format!("{package_name}::Rt::"))
                    .replace("package Rt;", &format!("package {package_name}::Rt;"));
                out.push_str(&bundle);
                out.push_str("package main;\n\n");
            }
        }
        RuntimeLinkage::Alias(path) => {
            // Generated code references the runtime as `Rt` directly.
            if path != "Rt" {
                out.push_str(&format!("BEGIN {{ *Rt:: = \\%{path}::; }}\n\n"));
            }
        }
    }
    out.push_str(&body);
    Ok((out, uses))
}

pub struct PerlBackend;

impl Backend for PerlBackend {
    fn name(&self) -> &str {
        "perl"
    }

    fn file_extension(&self) -> &str {
        "pl"
    }

    fn has_wasi_p1(&self, name: &str) -> bool {
        bundler().has_unit(&format!("wasi/{name}"))
    }

    fn feature_status(&self, feature: Feature) -> SupportStatus {
        match feature {
            // Perl NVs are IEEE doubles.
            // f32 re-rounding and the NaN paths mirror Ruby/Python's numeric conventions.
            Feature::Floats => SupportStatus::Supported,
            // Wasm-1.0 completion mirrors Ruby/Python's model.
            // It covers imported globals/memories/tables and multiple tables.
            // It also covers table bulk operations.
            Feature::ImportedGlobals
            | Feature::ImportedMemories
            | Feature::ImportedTables
            | Feature::MultipleTables
            | Feature::TableBulkOps => SupportStatus::Supported,
            // Tags are identity objects (reference equality via `==` on a blessed hash reference).
            // A thrown exception is a blessed `WasmException` that doubles as the `exnref`.
            // Traps stay uncatchable: see `emit_try_table`.
            Feature::ExceptionHandling => SupportStatus::Supported,
            // A flat trampoline with a body/entry split, the same shape as Ruby's.
            // Perl's real tail call, `goto &sub`, cannot leave the `eval` of a `try_table` body.
            Feature::TailCall => SupportStatus::Supported,
            _ => SupportStatus::Unsupported,
        }
    }

    fn generate(&self, module: &Module, opts: &GenOptions) -> Result<Vec<OutputFile>> {
        // Standalone output is a self-contained program: its package name is fixed, not derived.
        // Library output uses the requested name unchanged, after validating it.
        let package_name = if opts.mode == Mode::Standalone {
            STANDALONE_PACKAGE.to_string()
        } else {
            check_module_name(&opts.module_name)?;
            opts.module_name.clone()
        };

        // The Exit/Trap handlers in the standalone main need these.
        // They need them even when the module itself never references them.
        let source_trace = opts.mode == Mode::Standalone && has_source_lines(module);
        let mut extra_seeds = BTreeSet::new();
        if opts.mode == Mode::Standalone {
            extra_seeds.insert("rt/trap".to_string());
            extra_seeds.insert("rt/exit".to_string());
            if source_trace {
                extra_seeds.insert("rt/record_trap_frames".to_string());
                extra_seeds.insert("rt/source_trace".to_string());
            }
        }

        let (package_src, _) = generate_package_inner(
            module,
            &package_name,
            &opts.runtime,
            opts.default_wasi,
            &extra_seeds,
            opts.data_file.as_ref().map(|c| c.data_file_name.as_str()),
            opts.function_names,
        )?;

        let mut w = CodeWriter::new("\t");
        w.line("#!/usr/bin/env perl");
        w.line("# Generated by dewasm. Do not edit.");
        // Separate data blob: read once at load time from the data file next to this file.
        // The generated `substr($DATA_BLOB, o, len)` expressions then slice it.
        // Only emitted when there is data to put in the separate file.
        // Otherwise the generated code never reads it.
        if let Some(cfg) = &opts.data_file {
            if !module.datas.is_empty() {
                w.line("use File::Basename ();");
                w.line("my $DATA_BLOB = do {");
                w.indent();
                w.line(format!(
                    "open(my $fh, '<:raw', File::Basename::dirname(__FILE__) . '/' . {}) or die \"dewasm: cannot open data file: $!\\n\";",
                    perl_string(&cfg.data_file_name)
                ));
                w.line("local $/;");
                w.line("scalar <$fh>;");
                w.dedent();
                w.line("};");
            }
        }
        w.line("");
        w.raw(&package_src);

        if opts.mode == Mode::Standalone {
            let rt = match &opts.runtime {
                RuntimeLinkage::Embedded => format!("{package_name}::Rt"),
                RuntimeLinkage::Alias(_) => "Rt".to_string(),
            };
            let wasi = wasi_bundled(module, opts.default_wasi, bundler());
            w.line("");
            w.line("package main;");
            w.line("");
            if wasi {
                // The standalone runtime interface: a leading run of `--dir` and `--env` flags.
                // `--dir HOST::GUEST` mounts a host directory at a guest path, as `wasmtime` does.
                // `--env NAME=VAL` flags give the guest its only variables.
                // `--env NAME` with no value takes the one this process has, when it has one.
                // The run stops at `--` or the first non-flag token.
                // The rest is the guest's `argv[1..]`.
                w.line("use File::Basename ();");
                w.line("");
                w.line("my %_preopens;");
                w.line("my %_env;");
                w.line("my @_guest_args = @ARGV;");
                w.line("while (@_guest_args) {");
                w.indent();
                w.line("my $_a = $_guest_args[0];");
                w.line("if ($_a eq '--') { shift @_guest_args; last; }");
                w.line("my ($_flag, $_spec);");
                w.line("if ($_a eq '--dir' || $_a eq '--env') { $_flag = $_a; }");
                w.line("elsif (rindex($_a, '--dir=', 0) == 0 || rindex($_a, '--env=', 0) == 0) { $_flag = substr($_a, 0, 5); $_spec = substr($_a, 6); }");
                w.line("else { last; }");
                w.line("shift @_guest_args;");
                w.line("if (!defined $_spec) {");
                w.indent();
                w.line("if (!@_guest_args) { print STDERR $_flag eq '--dir' ? \"--dir requires a HOST::GUEST argument\\n\" : \"--env requires a NAME[=VAL] argument\\n\"; exit(1); }");
                w.line("$_spec = shift @_guest_args;");
                w.dedent();
                w.line("}");
                w.line("if ($_flag eq '--dir') {");
                w.indent();
                w.line("my $_sep = index($_spec, '::');");
                w.line("if ($_sep >= 0) { $_preopens{substr($_spec, $_sep + 2)} = substr($_spec, 0, $_sep); }");
                w.line("else { $_preopens{$_spec} = $_spec; }");
                w.dedent();
                w.line("} else {");
                w.indent();
                w.line("my $_sep = index($_spec, '=');");
                w.line("if ($_sep >= 0) { $_env{substr($_spec, 0, $_sep)} = substr($_spec, $_sep + 1); }");
                w.line("elsif (exists $ENV{$_spec}) { $_env{$_spec} = $ENV{$_spec}; }");
                w.dedent();
                w.line("}");
                w.dedent();
                w.line("}");
                w.line(format!(
                    "my $_inst = {package_name}->new({{}}, args => [File::Basename::basename($0), @_guest_args], env => \\%_env, preopens => \\%_preopens);"
                ));
            } else {
                w.line(format!("my $_inst = {package_name}->new({{}});"));
            }
            if source_trace {
                w.line(format!("$SIG{{__DIE__}} = \\&{rt}::record_trap_frames;"));
            }
            w.line("eval { $_inst->invoke('_start'); };");
            w.line("if (my $_e = $@) {");
            w.indent();
            w.line(format!(
                "exit($_e->{{code}}) if ref($_e) && $_e->isa('{rt}::Exit');"
            ));
            let trace = if source_trace {
                format!(" print STDERR \"$_\\n\" for {rt}::source_trace($_e, __FILE__);")
            } else {
                String::new()
            };
            w.line(format!(
                "if (ref($_e) && $_e->isa('{rt}::Trap')) {{ print STDERR \"trap: $_e->{{message}}\\n\";{trace} exit(134); }}"
            ));
            w.line("die $_e;");
            w.dedent();
            w.line("}");
            w.line("exit(0);");
        } else {
            // Library mode: the file must return true so embedders can `require` it.
            w.line("");
            w.line("1;");
        }

        let mut files = vec![OutputFile {
            name: format!("{}.pl", opts.module_name),
            contents: w.finish().into_bytes(),
        }];
        // The data file: every segment's bytes concatenated in segment order.
        // This matches the `data_offsets` prefix sums in the generated code.
        // Those sums are written into the `substr($DATA_BLOB, o, len)` slices.
        if let Some(cfg) = &opts.data_file {
            if !module.datas.is_empty() {
                let mut blob = Vec::new();
                for data in &module.datas {
                    blob.extend_from_slice(&data.data);
                }
                files.push(OutputFile {
                    name: cfg.data_file_name.clone(),
                    contents: blob,
                });
            }
        }
        Ok(files)
    }
}

/// The package a `--mode standalone` program defines.
/// It is fixed, since nothing outside a self-contained program observes it.
pub const STANDALONE_PACKAGE: &str = "Program";

/// The library-mode module name must be a Perl package name and is used unchanged.
/// A Perl package name is `::`-separated segments, each `[A-Za-z_][A-Za-z0-9_]*`.
/// Segments starting in lower case are legal Perl.
/// Only the *convention* reserves them for pragmas.
/// So the grammar does not reject them.
/// The caller picks the case it wants and gets exactly that.
fn check_module_name(name: &str) -> Result<()> {
    let ok = name.split("::").all(|seg| {
        is_ident(
            seg,
            |c| c.is_ascii_alphabetic() || c == '_',
            |c| c.is_ascii_alphanumeric() || c == '_',
        )
    });
    if ok {
        Ok(())
    } else {
        Err(module_name_error(
            "perl",
            name,
            "a package name: `::`-separated segments each matching [A-Za-z_][A-Za-z0-9_]* (e.g. Add, Dewasm::Sqlite3)",
        ))
    }
}

/// Perl single-quoted string literal.
/// It does no interpolation, so `$`/`@` in wasm names stay plain characters.
/// Raw control bytes are legal inside single quotes.
pub fn perl_string(s: &str) -> String {
    let mut out = String::from("'");
    for c in s.chars() {
        match c {
            '\'' => out.push_str("\\'"),
            '\\' => out.push_str("\\\\"),
            c => out.push(c),
        }
    }
    out.push('\'');
    out
}

fn hex_bytes(data: &[u8]) -> String {
    format!("pack('H*', '{}')", hex_string(data))
}

pub use dewasm_backend::WASI_PREVIEW1_FUNCTIONS;

fn temp(t: Temp) -> String {
    format!("$s{}", t.depth)
}

fn default_value(ty: ValType) -> &'static str {
    dewasm_backend::default_value(ty, "undef")
}

/// How a value type is spelled inside a structural type key ([`type_key`]).
/// It is the shared wasm spelling.
fn val_name(ty: ValType) -> &'static str {
    dewasm_backend::val_name(ty)
}

/// What a `try_table`'s outer dispatch (`emit_try_table`) does for one outcome.
/// It is a pure control transfer, never an expression render.
/// A deferred escape's operands are always written at its point of origin.
/// Those operands are a `Label`'s `assigns` or a `Return`'s values.
/// The write happens before the escape ever crosses an `eval`.
/// It is done by `materialize_escape`, called from `branch` and from `emit_classify`.
/// By the time an `Escape` sits in a `try_table`'s outcome table, nothing is left to compute.
/// It only has somewhere left to go.
#[derive(Clone, Copy)]
enum Escape {
    /// `last`/`next` on `label`'s own frame; its `assigns` (if any) are already applied.
    Label { label: u32, is_loop: bool },
    /// `return` of the function's own result arity.
    /// The values are already sitting in `$__tt_ret0..$__tt_ret{count - 1}`.
    Return { count: usize },
}

impl Escape {
    fn of(target: &BrTarget) -> Self {
        match target {
            BrTarget::Return { values } => Escape::Return {
                count: values.len(),
            },
            BrTarget::Label { label, is_loop, .. } => Escape::Label {
                label: *label,
                is_loop: *is_loop,
            },
        }
    }

    /// The label a `cross_eval_barrier` check compares against: `None` for `Return`.
    /// A `Return` always leaves every open `try_table`, no matter which frame emitted it.
    fn target_label(&self) -> Option<u32> {
        match self {
            Escape::Return { .. } => None,
            Escape::Label { label, .. } => Some(*label),
        }
    }
}

struct Gen<'a> {
    module: &'a Module,
    default_wasi: bool,
    /// `GenOptions::function_names`: a generated sub carries the module's own name after its index.
    function_names: bool,
    /// Runtime units the generated code references.
    uses: RefCell<BTreeSet<String>>,
    /// Defined functions (function index space) containing a tail call.
    /// These are the ones split into `_fN_body` plus a trampoline entry.
    tail_callers: BTreeSet<u32>,
    /// When `Some`, data segments go into a separate binary data file of this filename.
    /// The file is loaded once into the file-scoped `$DATA_BLOB`.
    /// The segments are then not embedded as `pack('H*', ...)` literals.
    /// `data_offsets[i]` locates segment `i` in the blob.
    data_file: Option<String>,
    data_offsets: Vec<usize>,
    /// The runtime's package name as generated code spells it.
    /// It is `Rt` under `Alias` linkage and `<Package>::Rt` under `Embedded`.
    rt_name: String,
    /// Stack of currently open `try_table` `eval` barriers, innermost last.
    /// See `branch`, `cross_eval_barrier`, and `emit_try_table`.
    eval_barriers: RefCell<Vec<(u32, RefCell<Vec<Escape>>)>>,
    /// Whether the function body being rendered used the `$__ft` float fast-path scratch.
    /// See `float_fast`.
    /// It is reset per function and read to emit its declaration.
    float_temp_used: Cell<bool>,
    /// The highest `$__fa{h}`/`$__fb{h}` operand-pair height the body being rendered used.
    /// It is 0 for none and reset per function.
    float_pair_height: Cell<u32>,
    /// Whether the body being rendered accessed linear memory inline (any load or store).
    /// Such a body needs the `$__mem` reference to the byte string.
    /// It is reset per function.
    mem_ref_used: Cell<bool>,
    /// Whether the body bound a non-leaf load address to `$__ma`; reset per function.
    mem_load_addr_used: Cell<bool>,
    /// Whether the body bound a non-leaf store address to `$__msa`; reset per function.
    mem_store_addr_used: Cell<bool>,
    /// Whether the body bound a non-leaf store value to `$__mv`; reset per function.
    mem_store_value_used: Cell<bool>,
}

impl<'a> Gen<'a> {
    /// The Perl expression yielding a data segment's bytes.
    /// It is a slice of `$DATA_BLOB` when `--data-file` is on.
    /// Otherwise it is an inline `pack('H*', ...)` literal.
    /// Both yield a byte string.
    fn data_expr(&self, seg: usize, data: &[u8]) -> String {
        if self.data_file.is_some() {
            let o = self.data_offsets[seg];
            format!("substr($DATA_BLOB, {o}, {})", data.len())
        } else {
            hex_bytes(data)
        }
    }

    fn use_unit(&self, id: &str) {
        self.uses.borrow_mut().insert(id.to_string());
    }

    /// The sub name of defined function `func_idx`: `_f{idx}`.
    /// With `function_names` it also carries the module's own name, as `_f12_sqlite3VdbeExec`.
    fn func_name(&self, func_idx: u32) -> String {
        let suffix =
            dewasm_backend::function_name_suffix(self.module, func_idx, self.function_names);
        format!("_f{func_idx}{suffix}")
    }

    /// Reference a runtime helper, recording its unit.
    fn rt(&self, name: &str) -> String {
        self.use_unit(&format!("rt/{name}"));
        format!("{}::{name}", self.rt_name)
    }

    /// The runtime class name for `scope` (`Memory`, `Table`, `Global`).
    /// It records the scope's prelude unit.
    fn rt_class(&self, scope: &str, class: &str) -> String {
        self.use_unit(&format!("{scope}/_package"));
        format!("{}::{class}", self.rt_name)
    }

    fn resolve_import_string(&self, kind: &str, module: &str, name: &str) -> String {
        format!(
            "{}({}($imports, {}, {}), {}, {}, {})",
            self.rt("check_import_kind"),
            self.rt("resolve_import"),
            perl_string(module),
            perl_string(name),
            perl_string(kind),
            perl_string(module),
            perl_string(name)
        )
    }

    fn package(&self, w: &mut CodeWriter, package_name: &str) {
        w.line(format!("package {package_name} {{"));
        w.indent();
        self.constants(w);
        w.line("");
        self.initialize(w);
        w.line("");
        self.helpers(w);
        for (i, func) in self.module.funcs.iter().enumerate() {
            w.line("");
            let idx = self.module.num_imported_funcs() as usize + i;
            self.function(w, idx as u32, func);
        }
        w.dedent();
        w.line("}");
    }

    fn constants(&self, w: &mut CodeWriter) {
        let m = self.module;
        let mut global_exports: Vec<(String, u32)> = Vec::new();
        let mut table_exports: Vec<(String, u32)> = Vec::new();
        let mut tag_exports: Vec<(String, u32)> = Vec::new();
        let mut memory_export_names: Vec<String> = Vec::new();
        for export in &m.exports {
            match export.kind {
                ExportKind::Global(idx) => global_exports.push((export.name.clone(), idx)),
                ExportKind::Table(idx) => table_exports.push((export.name.clone(), idx)),
                ExportKind::Tag(idx) => tag_exports.push((export.name.clone(), idx)),
                ExportKind::Memory => memory_export_names.push(export.name.clone()),
                ExportKind::Func(_) => {}
            }
        }
        let entries = |pairs: &[(String, u32)], prefix: &str| {
            pairs
                .iter()
                .map(|(name, idx)| {
                    format!(
                        "{} => {}",
                        perl_string(name),
                        perl_string(&format!("{prefix}{idx}"))
                    )
                })
                .collect::<Vec<_>>()
                .join(", ")
        };
        w.line(format!(
            "our %GLOBAL_EXPORTS = ({});",
            entries(&global_exports, "g")
        ));
        w.line(format!(
            "our %TABLE_EXPORTS = ({});",
            entries(&table_exports, "t")
        ));
        w.line(format!(
            "our %TAG_EXPORTS = ({});",
            entries(&tag_exports, "tag")
        ));
        let mem_set = memory_export_names
            .iter()
            .map(|n| format!("{} => 1", perl_string(n)))
            .collect::<Vec<_>>()
            .join(", ");
        w.line(format!("our %MEMORY_EXPORTS = ({mem_set});"));
    }

    fn initialize(&self, w: &mut CodeWriter) {
        let m = self.module;
        let wasi_fallback = wasi_bundled(m, self.default_wasi, bundler());
        w.line("sub new {");
        w.indent();
        if wasi_fallback {
            w.line("my ($class, $imports, %opts) = @_;");
        } else {
            w.line("my ($class, $imports) = @_;");
        }
        w.line("$imports = {} unless defined $imports;");
        w.line("my $self = bless({}, $class);");
        // Built once, before anything that parks a target or stores one in a table.
        // A tail call reads its target out of here rather than building a closure per hop.
        // It also reuses the one argument array.
        if !self.tail_callers.is_empty() {
            let bodies: Vec<String> = self
                .tail_callers
                .iter()
                .map(|f| format!("sub {{ return $self->{}_body(@_); }}", self.func_name(*f)))
                .collect();
            w.line(format!("$self->{{__tm}} = [{}];", bodies.join(", ")));
            w.line("$self->{__ta} = [];");
            w.line("$self->{__tf} = undef;");
        }
        if wasi_fallback {
            w.line("$self->{_wasi} = undef;");
            w.line("$self->{_wasi_args} = $opts{args} // [];");
            w.line("$self->{_wasi_env} = $opts{env} // {};");
            w.line("$self->{_wasi_preopens} = $opts{preopens} // {};");
        }

        if let Some(import) = &m.imported_memory {
            w.line(format!(
                "$self->{{memory}} = {} // $self->_missing({}, {});",
                self.resolve_import_string("memory", &import.module, &import.name),
                perl_string(&import.module),
                perl_string(&import.name),
            ));
        } else if let Some(mem) = &m.memory {
            let max = mem
                .max_pages
                .map(|p| p.to_string())
                .unwrap_or_else(|| "undef".to_string());
            w.line(format!(
                "$self->{{memory}} = {}->new({}, {});",
                self.rt_class("memory", "Memory"),
                mem.min_pages,
                max
            ));
        } else {
            w.line("$self->{memory} = undef;");
        }

        for (i, import) in m.imported_tables.iter().enumerate() {
            w.line(format!(
                "$self->{{t{i}}} = {} // $self->_missing({}, {});",
                self.resolve_import_string("table", &import.module, &import.name),
                perl_string(&import.module),
                perl_string(&import.name),
            ));
        }
        let num_imported_tables = m.num_imported_tables();
        for (i, table) in m.tables.iter().enumerate() {
            let idx = num_imported_tables as usize + i;
            let max = table
                .max
                .map(|p| p.to_string())
                .unwrap_or_else(|| "undef".to_string());
            w.line(format!(
                "$self->{{t{idx}}} = {}->new({}, {max});",
                self.rt_class("table", "Table"),
                table.min
            ));
        }

        for (i, import) in m.imported_funcs.iter().enumerate() {
            // Fallback order: explicit import -> bundled WASI unit -> ENOSYS stub.
            // Non-WASI imports stay required (a missing one is a link error).
            let fallback = if is_wasi_module(&import.module) && self.default_wasi {
                let unit = format!("wasi/{}", import.name);
                if bundler().has_unit(&unit) {
                    self.use_unit(&unit);
                    self.use_unit("wasi/_package");
                    format!("$self->_wasi_import({})", perl_string(&import.name))
                } else {
                    "sub { return 52 }".to_string() // ENOSYS: not implemented yet
                }
            } else {
                self.use_unit("rt/link_error");
                format!(
                    "$self->_missing({}, {})",
                    perl_string(&import.module),
                    perl_string(&import.name)
                )
            };
            w.line(format!(
                "$self->{{if{i}}} = {} // {fallback};",
                self.resolve_import_string("func", &import.module, &import.name)
            ));
        }

        for (i, import) in m.imported_globals.iter().enumerate() {
            w.line(format!(
                "$self->{{g{i}}} = {} // $self->_missing({}, {});",
                self.resolve_import_string("global", &import.module, &import.name),
                perl_string(&import.module),
                perl_string(&import.name),
            ));
        }
        let num_imported_globals = m.imported_globals.len();
        for (i, global) in m.globals.iter().enumerate() {
            let idx = num_imported_globals + i;
            w.line(format!(
                "$self->{{g{idx}}} = {}->new({});",
                self.rt_class("global", "Global"),
                self.expr(&global.init)
            ));
        }

        for (i, import) in m.imported_tags.iter().enumerate() {
            w.line(format!(
                "$self->{{tag{i}}} = {} // $self->_missing({}, {});",
                self.resolve_import_string("tag", &import.module, &import.name),
                perl_string(&import.module),
                perl_string(&import.name),
            ));
        }
        for i in 0..m.tags.len() {
            w.line(format!(
                "$self->{{tag{}}} = {}();",
                m.imported_tags.len() + i,
                self.rt("tag")
            ));
        }

        for (i, elem) in m.elems.iter().enumerate() {
            let items = || {
                elem.items
                    .iter()
                    .map(|item| match item {
                        ElemItem::Func(func_idx) => self.func_pair(*func_idx),
                        ElemItem::Null => "undef".to_string(),
                        ElemItem::Global(idx) => format!("$self->{{g{idx}}}{{value}}"),
                    })
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            match &elem.kind {
                ElemKind::Declared => w.line(format!("$self->{{elem{i}}} = [];")),
                ElemKind::Passive => w.line(format!("$self->{{elem{i}}} = [{}];", items())),
                ElemKind::Active {
                    table_index,
                    offset,
                } => {
                    self.use_unit("table/init");
                    w.line(format!("$self->{{elem{i}}} = [{}];", items()));
                    let offset = self.expr(offset);
                    w.line(format!(
                        "$self->{{t{table_index}}}->init({offset}, $self->{{elem{i}}}, 0, {});",
                        elem.items.len()
                    ));
                    w.line(format!("$self->{{elem{i}}} = [];"));
                }
            }
        }

        for (i, data) in m.datas.iter().enumerate() {
            match &data.offset {
                Some(offset) => {
                    self.use_unit("memory/init");
                    w.line(format!(
                        "$self->{{memory}}->init({}, {}, 0, {});",
                        self.expr(offset),
                        self.data_expr(i, &data.data),
                        data.data.len()
                    ));
                    w.line(format!("$self->{{data{i}}} = '';"));
                }
                None => {
                    w.line(format!(
                        "$self->{{data{i}}} = {};",
                        self.data_expr(i, &data.data)
                    ));
                }
            }
        }

        let mut export_entries = Vec::new();
        for export in &m.exports {
            if let ExportKind::Func(idx) = export.kind {
                export_entries.push(format!(
                    "{} => {}",
                    perl_string(&export.name),
                    self.func_closure(idx)
                ));
            }
        }
        w.line(format!(
            "$self->{{exports}} = {{{}}};",
            export_entries.join(", ")
        ));

        // Let import providers bind to the constructed instance.
        if !m.imported_funcs.is_empty() {
            w.line("for my $_p (values %$imports) {");
            w.indent();
            w.line("my $_r = ref($_p);");
            w.line("$_p->attach($self) if $_r && $_r ne 'HASH' && $_r ne 'ARRAY' && $_r ne 'CODE' && $_p->can('attach');");
            w.dedent();
            w.line("}");
        }
        if wasi_fallback {
            w.line("$self->{_wasi}->attach($self) if defined $self->{_wasi};");
        }

        if let Some(start) = m.start {
            w.line(format!("{};", self.call_string(start, &[])));
        }
        w.line("return $self;");
        w.dedent();
        w.line("}");
    }

    fn helpers(&self, w: &mut CodeWriter) {
        w.line("sub invoke {");
        w.indent();
        w.line("my ($self, $name, @args) = @_;");
        w.line("return $self->{exports}{$name}->(@args);");
        w.dedent();
        w.line("}");
        w.line("");
        w.line("sub global_get {");
        w.indent();
        w.line("my ($self, $name) = @_;");
        w.line("return $self->{$GLOBAL_EXPORTS{$name}}{value};");
        w.dedent();
        w.line("}");
        w.line("");
        // The boxed Rt::Global itself (not its current value).
        // A host embedder or another dewasm instance imports it as a shared mutable cell.
        w.line("sub global_export {");
        w.indent();
        w.line("my ($self, $name) = @_;");
        w.line("return $self->{$GLOBAL_EXPORTS{$name}};");
        w.dedent();
        w.line("}");
        w.line("");
        w.line("sub table_export {");
        w.indent();
        w.line("my ($self, $name) = @_;");
        w.line("return $self->{$TABLE_EXPORTS{$name}};");
        w.dedent();
        w.line("}");
        w.line("");
        w.line("sub tag_export {");
        w.indent();
        w.line("my ($self, $name) = @_;");
        w.line("return $self->{$TAG_EXPORTS{$name}};");
        w.dedent();
        w.line("}");
        w.line("");
        // Provider protocol: an instance is itself a valid import value.
        w.line("sub wasm_import {");
        w.indent();
        w.line("my ($self, $name) = @_;");
        w.line("return $self->{exports}{$name} if exists $self->{exports}{$name};");
        w.line("return $self->{$GLOBAL_EXPORTS{$name}} if exists $GLOBAL_EXPORTS{$name};");
        w.line("return $self->{$TABLE_EXPORTS{$name}} if exists $TABLE_EXPORTS{$name};");
        w.line("return $self->{$TAG_EXPORTS{$name}} if exists $TAG_EXPORTS{$name};");
        w.line("return $self->{memory} if exists $MEMORY_EXPORTS{$name};");
        w.line("return undef;");
        w.dedent();
        w.line("}");
        w.line("");
        w.line("sub _missing {");
        w.indent();
        w.line("my ($self, $mod, $name) = @_;");
        w.line(format!(
            "{}(\"missing import $mod.$name\");",
            self.rt("link_error")
        ));
        w.dedent();
        w.line("}");
        if wasi_bundled(self.module, self.default_wasi, bundler()) {
            // The bundled-WASI fallback, constructed lazily on the first unresolved WASI import.
            // So a provider that covers every import keeps it unbuilt.
            w.line("");
            w.line("sub _wasi_import {");
            w.indent();
            w.line("my ($self, $name) = @_;");
            w.line(format!(
                "$self->{{_wasi}} = {}::WASI->new(args => $self->{{_wasi_args}}, env => $self->{{_wasi_env}}, preopens => $self->{{_wasi_preopens}}) unless defined $self->{{_wasi}};",
                self.rt_name
            ));
            w.line("my $wasi = $self->{_wasi};");
            w.line("my $method = \"wasi_$name\";");
            w.line("return sub { return $wasi->$method(@_); };");
            w.dedent();
            w.line("}");
        }
    }

    fn func_type_symbol(&self, func_idx: u32) -> String {
        self.type_symbol_of(self.module.func_type(func_idx))
    }

    fn type_symbol(&self, type_idx: u32) -> String {
        self.type_symbol_of(&self.module.types[type_idx as usize])
    }

    /// A structural type key (see [`type_key`]) as a Perl string literal.
    /// The table stores it, and `call_indirect` compares it.
    fn type_symbol_of(&self, ty: &dewasm_core::ir::FuncType) -> String {
        perl_string(&type_key(ty, val_name))
    }

    fn func_closure(&self, func_idx: u32) -> String {
        if (func_idx as usize) < self.module.imported_funcs.len() {
            format!("$self->{{if{func_idx}}}")
        } else {
            format!("sub {{ return $self->{}(@_); }}", self.func_name(func_idx))
        }
    }

    /// A `funcref` value: the `[type_key, coderef]` pair tables store.
    /// A tail-calling function carries a code reference for its body as a third element.
    /// `table/tail_ref` hands it to the trampoline, so a chain through the table stays flat.
    fn func_pair(&self, func_idx: u32) -> String {
        let base = format!(
            "{}, {}",
            self.func_type_symbol(func_idx),
            self.func_closure(func_idx)
        );
        match self.tail_body_slot(func_idx) {
            Some(k) => format!("[{base}, $self->{{__tm}}[{k}]]"),
            None => format!("[{base}]"),
        }
    }

    fn call_string(&self, func_idx: u32, args: &[String]) -> String {
        let args = args.join(", ");
        if (func_idx as usize) < self.module.imported_funcs.len() {
            format!("$self->{{if{func_idx}}}->({args})")
        } else {
            format!("$self->{}({args})", self.func_name(func_idx))
        }
    }

    fn function(&self, w: &mut CodeWriter, idx: u32, func: &Func) {
        let ty = &self.module.types[func.type_idx as usize];
        let mut params = String::new();
        for i in 0..ty.params.len() {
            params.push_str(&format!(", $l{i}"));
        }
        // A tail-calling function's real code lives in `_fN_body`.
        // It returns a thunk instead of growing the stack.
        // The public `_fN` is the trampoline that unwraps the thunks.
        // So every existing call site is unchanged.
        let is_tail_caller = self.tail_callers.contains(&idx);
        if is_tail_caller {
            self.use_unit("rt/tail_call");
            w.line(format!("sub {} {{", self.func_name(idx)));
            w.indent();
            w.line(format!(
                "return {}::trampoline($_[0], $_[0]->{}_body(@_[1 .. $#_]));",
                self.rt_name,
                self.func_name(idx)
            ));
            w.dedent();
            w.line("}");
            w.line("");
        }
        let name = if is_tail_caller {
            format!("{}_body", self.func_name(idx))
        } else {
            self.func_name(idx)
        };
        w.line(format!("sub {name} {{"));
        w.indent();
        w.line(format!("my ($self{params}) = @_;"));
        // The explicit call-depth limit.
        // `local` restores the counter on every exit path, including a trap's die-unwind.
        // Each call adds a frame-size weight, not 1.
        // A pure count lets fat-frame recursion heap-allocate more than 1 GB before the limit.
        // The specification's `skip-stack-guard-page` has such a frame, with 1056 locals.
        // Byte-bounded native stacks exhaust in a few hundred frames instead.
        self.use_unit("rt/exhausted");
        let frame_weight = 1 + (ty.params.len() + func.locals.len() + func.temps.len()) / 8;
        w.line(format!(
            "local ${0}::DEPTH = ${0}::DEPTH + {frame_weight};",
            self.rt_name
        ));
        w.line(format!(
            "{}() if ${1}::DEPTH > ${1}::LIMIT;",
            self.rt("exhausted"),
            self.rt_name
        ));
        // A fresh Perl lexical is already `undef`.
        // So a run defaulting to `undef` needs no initializer.
        for run in local_runs(&func.locals, default_value) {
            let default = default_value(func.locals[run.start]);
            let names: Vec<String> = run.map(|k| format!("$l{}", ty.params.len() + k)).collect();
            let decl = match names.as_slice() {
                [one] => one.clone(),
                many => format!("({})", many.join(", ")),
            };
            if default == "undef" {
                w.line(format!("my {decl};"));
            } else if names.len() == 1 {
                w.line(format!("my {decl} = {default};"));
            } else {
                w.line(format!("my {decl} = ({default}) x {};", names.len()));
            }
        }
        // Temps default to 0.
        // Every temp is assigned before any reachable read (valid wasm).
        // So the value only guards against reading `undef`.
        let mut depths: Vec<u32> = func.temps.iter().map(|t| t.depth).collect();
        depths.dedup();
        for d in depths {
            w.line(format!("my $s{d} = 0;"));
        }
        if seq_has_br_table(&func.body) {
            w.line("my $_bt = 0;");
        }
        // A `return` (or a branch to the function frame) may have to cross a `try_table`'s `eval`.
        // It then writes its values here first (`materialize_escape`).
        // One set is shared by every `try_table` in the function.
        // At most one escape is ever in flight.
        // It only ever heads to this same final `return`, however many `eval`s it has to leave.
        if !ty.results.is_empty() && seq_has_try_table(&func.body) {
            let names: Vec<String> = (0..ty.results.len())
                .map(|i| format!("$__tt_ret{i}"))
                .collect();
            let decl = match names.as_slice() {
                [one] => one.clone(),
                many => format!("({})", many.join(", ")),
            };
            w.line(format!("my {decl};"));
        }
        // The body renders first, into its own writer.
        // The float fast path (`float_fast`) discovers its scratch-lexical needs while rendering.
        // So do the inline memory accesses (`load_expr`, `store_stmt`).
        // The declarations must precede the spliced body.
        self.float_temp_used.set(false);
        self.float_pair_height.set(0);
        self.mem_ref_used.set(false);
        self.mem_load_addr_used.set(false);
        self.mem_store_addr_used.set(false);
        self.mem_store_value_used.set(false);
        let mut bw = CodeWriter::new("\t");
        // Body lines sit two levels deep: the package block and the sub.
        bw.indent();
        bw.indent();
        self.emit_seq(&mut bw, &func.body);
        let body = bw.finish();
        if self.float_temp_used.get() {
            w.line("my $__ft;");
        }
        let pairs = self.float_pair_height.get();
        if pairs > 0 {
            let names: Vec<String> = (1..=pairs)
                .flat_map(|h| [format!("$__fa{h}"), format!("$__fb{h}")])
                .collect();
            w.line(format!("my ({});", names.join(", ")));
        }
        if self.mem_ref_used.get() {
            // One reference per call.
            // `grow` appends to the same scalar in place.
            // So the reference stays valid across calls.
            w.line("my $__mem = \\$self->{memory}{data};");
        }
        if self.mem_load_addr_used.get() {
            w.line("my $__ma;");
        }
        match (
            self.mem_store_addr_used.get(),
            self.mem_store_value_used.get(),
        ) {
            (true, true) => w.line("my ($__msa, $__mv);"),
            (true, false) => w.line("my $__msa;"),
            (false, true) => w.line("my $__mv;"),
            (false, false) => {}
        }
        w.raw(&body);
        w.line("return;");
        w.dedent();
        w.line("}");
    }

    /// Emit a statement sequence.
    /// Structured frames map directly onto Perl's labeled blocks/loops.
    /// A referenced `Block` is `Ln: { ... }`.
    /// A referenced `Loop` is `Ln: while (1) { ...; last Ln; }`.
    /// A wasm loop label is a continue-target, and falling off the body exits.
    /// A referenced `If` gets a labeled block wrapper.
    /// Unreferenced labels need no frame at all: bodies are spliced inline.
    fn emit_seq(&self, w: &mut CodeWriter, stmts: &[Stmt]) {
        for stmt in stmts {
            match stmt {
                Stmt::Block { label, body } => {
                    if label.referenced {
                        w.line(format!("L{}: {{", label.id));
                        w.indent();
                        self.emit_seq(w, body);
                        w.dedent();
                        w.line("}");
                    } else {
                        self.emit_seq(w, body);
                    }
                }
                Stmt::Loop { label, body } => {
                    if label.referenced {
                        w.line(format!("L{}: while (1) {{", label.id));
                        w.indent();
                        self.emit_seq(w, body);
                        w.line(format!("last L{};", label.id));
                        w.dedent();
                        w.line("}");
                    } else {
                        // No `br` targets this loop, so it never repeats.
                        self.emit_seq(w, body);
                    }
                }
                Stmt::If {
                    label,
                    cond,
                    then,
                    els,
                } => {
                    if label.referenced {
                        w.line(format!("L{}: {{", label.id));
                        w.indent();
                    }
                    w.line(format!("if ({}) {{", self.cond(cond)));
                    w.indent();
                    self.emit_seq(w, then);
                    w.dedent();
                    if els.is_empty() {
                        w.line("}");
                    } else {
                        w.line("} else {");
                        w.indent();
                        self.emit_seq(w, els);
                        w.dedent();
                        w.line("}");
                    }
                    if label.referenced {
                        w.dedent();
                        w.line("}");
                    }
                }
                Stmt::TryTable {
                    label,
                    catches,
                    body,
                } => {
                    // Labeled only when something in `body` targets the `try_table`'s own frame.
                    // That is a direct `br`/`br_if`/`br_table` at relative depth 0.
                    // Such a branch is legal wasm.
                    // It lands exactly where the `try_table`'s own fallthrough would.
                    // Everything else reaches "just past the try_table" via the outcome dispatch.
                    // That dispatch is in `emit_try_table` and never needs this label.
                    if label.referenced {
                        w.line(format!("L{}: {{", label.id));
                        w.indent();
                    }
                    self.emit_try_table(w, label.id, catches, body);
                    if label.referenced {
                        w.dedent();
                        w.line("}");
                    }
                }
                // Every other statement is a leaf; `simple_stmt` matches all of them exhaustively.
                // So a new variant is a compile error there rather than silent output.
                _ => self.simple_stmt(w, stmt),
            }
        }
    }

    fn simple_stmt(&self, w: &mut CodeWriter, stmt: &Stmt) {
        match stmt {
            Stmt::Assign { dst, expr } => {
                w.line(format!("{} = {};", temp(*dst), self.expr(expr)));
            }
            Stmt::LocalSet { idx, expr } => {
                w.line(format!("$l{idx} = {};", self.expr(expr)));
            }
            Stmt::GlobalSet { idx, expr } => {
                w.line(format!("$self->{{g{idx}}}{{value}} = {};", self.expr(expr)));
            }
            Stmt::Store {
                op,
                addr,
                value,
                offset,
            } => self.store_stmt(w, *op, addr, value, *offset),
            Stmt::Br(target) => self.branch(w, target),
            Stmt::BrIf { cond, target } => {
                w.line(format!("if ({}) {{", self.cond(cond)));
                w.indent();
                self.branch(w, target);
                w.dedent();
                w.line("}");
            }
            Stmt::BrTable {
                index,
                targets,
                default,
            } => {
                if targets.is_empty() {
                    self.branch(w, default);
                    return;
                }
                w.line(format!("$_bt = {};", self.expr(index)));
                for (n, target) in targets.iter().enumerate() {
                    let kw = if n == 0 { "if" } else { "} elsif" };
                    w.line(format!("{kw} ($_bt == {n}) {{"));
                    w.indent();
                    self.branch(w, target);
                    w.dedent();
                }
                w.line("} else {");
                w.indent();
                self.branch(w, default);
                w.dedent();
                w.line("}");
            }
            // Routed through `branch`, not emitted as a plain `return` here.
            // Wasm's `return` is semantically "branch to the function frame".
            // So is the function's own trailing fallthrough.
            // A plain Perl `return` only exits an outer `eval`, not the sub.
            // So one written directly here would silently misbehave inside a `try_table`'s body.
            Stmt::Return { values } => self.branch(
                w,
                &BrTarget::Return {
                    values: values.clone(),
                },
            ),
            Stmt::Call {
                func,
                args,
                results,
            } => {
                let args: Vec<String> = args.iter().map(|a| self.expr(a)).collect();
                let call = self.call_string(*func, &args);
                w.line(assign_results(results, call));
            }
            Stmt::CallIndirect {
                type_idx,
                table_index,
                index,
                args,
                results,
            } => {
                self.use_unit("table/call");
                let mut call_args = vec![self.expr(index), self.type_symbol(*type_idx)];
                call_args.extend(args.iter().map(|a| self.expr(a)));
                let call = format!("$self->{{t{table_index}}}->call({})", call_args.join(", "));
                w.line(assign_results(results, call));
            }
            Stmt::MemoryGrow { dst, delta } => {
                self.use_unit("memory/grow");
                w.line(format!(
                    "{} = $self->{{memory}}->grow({});",
                    temp(*dst),
                    self.expr(delta)
                ));
            }
            Stmt::MemoryCopy { dst, src, len } => {
                self.use_unit("memory/copy");
                w.line(format!(
                    "$self->{{memory}}->copy({}, {}, {});",
                    self.reduced(dst),
                    self.reduced(src),
                    self.reduced(len)
                ));
            }
            Stmt::MemoryFill { dst, val, len } => {
                self.use_unit("memory/fill");
                w.line(format!(
                    "$self->{{memory}}->fill({}, {}, {});",
                    self.reduced(dst),
                    self.reduced(val),
                    self.reduced(len)
                ));
            }
            Stmt::MemoryInit { seg, dst, src, len } => {
                self.use_unit("memory/init");
                w.line(format!(
                    "$self->{{memory}}->init({}, $self->{{data{seg}}}, {}, {});",
                    self.expr(dst),
                    self.expr(src),
                    self.expr(len)
                ));
            }
            Stmt::DataDrop { seg } => {
                w.line(format!("$self->{{data{seg}}} = '';"));
            }
            // A thunk, never a plain call.
            // The callee must run after this frame and every `eval` a `try_table` opened are gone.
            // Escaping the thunk as a return is what unwinds them.
            // The target is the callee's *body* where it has one.
            // So a mutual chain runs in the one outermost trampoline.
            // It does not enter a fresh trampoline per hop.
            Stmt::ReturnCall { func, args } => {
                // A code reference for the callee's *body* where it has one.
                // It is taken from the table built once at instantiation.
                // So no closure is allocated per hop.
                let target = match self.tail_body_slot(*func) {
                    Some(k) => format!("$self->{{__tm}}[{k}]"),
                    None => self.func_closure(*func),
                };
                let args: Vec<String> = args.iter().map(|a| self.expr(a)).collect();
                self.park_tail(w, &target, &args);
            }
            Stmt::ReturnCallIndirect {
                type_idx,
                table_index,
                index,
                args,
            } => {
                self.use_unit("table/tail_ref");
                // The slot is resolved, and its traps raised, here rather than in the trampoline.
                // An indirect tail call's checks happen at the instruction.
                // They do not happen after the frame is gone.
                let target = format!(
                    "$self->{{t{table_index}}}->tail_ref({}, {})",
                    self.expr(index),
                    self.type_symbol(*type_idx)
                );
                let args: Vec<String> = args.iter().map(|a| self.expr(a)).collect();
                self.park_tail(w, &target, &args);
            }
            Stmt::Unreachable => {
                w.line(format!("{}('unreachable');", self.rt("trap")));
            }
            Stmt::Throw { tag, args } => {
                let args: Vec<String> = args.iter().map(|a| self.expr(a)).collect();
                w.line(format!(
                    "{}($self->{{tag{tag}}}, [{}]);",
                    self.rt("wasm_exception"),
                    args.join(", ")
                ));
            }
            Stmt::ThrowRef { exn } => {
                w.line(format!("{}({});", self.rt("throw_ref"), self.expr(exn)));
            }
            Stmt::SourceLine(pos) => {
                let file = &self.module.debug_files[pos.file as usize];
                w.line(format!("# {file}:{}", pos.line));
            }
            Stmt::TableInit {
                seg,
                table_index,
                dst,
                src,
                len,
            } => {
                self.use_unit("table/init");
                w.line(format!(
                    "$self->{{t{table_index}}}->init({}, $self->{{elem{seg}}}, {}, {});",
                    self.expr(dst),
                    self.expr(src),
                    self.expr(len)
                ));
            }
            Stmt::TableCopy {
                dst_table,
                src_table,
                dst,
                src,
                len,
            } => {
                self.use_unit("table/copy");
                w.line(format!(
                    "$self->{{t{dst_table}}}->copy({}, $self->{{t{src_table}}}, {}, {});",
                    self.expr(dst),
                    self.expr(src),
                    self.expr(len)
                ));
            }
            Stmt::ElemDrop { seg } => {
                w.line(format!("$self->{{elem{seg}}} = [];"));
            }
            Stmt::Block { .. } | Stmt::Loop { .. } | Stmt::If { .. } | Stmt::TryTable { .. } => {
                unreachable!("structured statement routed to simple_stmt")
            }
        }
    }

    fn return_stmt(&self, w: &mut CodeWriter, values: &[Expr]) {
        match values {
            [] => w.line("return;"),
            [v] => w.line(format!("return {};", self.expr(v))),
            vs => {
                let vs = vs
                    .iter()
                    .map(|v| self.expr(v))
                    .collect::<Vec<_>>()
                    .join(", ");
                w.line(format!("return ({vs});"));
            }
        }
    }

    /// A branch is a direct `last`/`next` on the target frame's label.
    /// `last Ln` exits a block/if frame, and `next Ln` re-enters a loop head.
    /// Branch operands travel through the frame's result temps via `assigns` first.
    /// The IR builder already filtered out self-assignments.
    ///
    /// One case is not a direct `last`/`next`: a target beyond an open `try_table`'s `eval`.
    /// See `cross_eval_barrier`.
    /// Perl's `last`/`next` cannot reliably cross an `eval BLOCK`.
    /// The "Exiting eval via last" behavior is deprecated.
    /// Neither can a plain `return`: it silently returns from the `eval` alone.
    /// The outer sub then keeps running.
    /// So such a branch writes its own operands right here (`materialize_escape`).
    /// This write is still inside the `eval`.
    /// The branch then sets an outcome variable.
    /// `emit_try_table`'s own dispatch is emitted one syntactic level further out.
    /// That dispatch eventually performs the control transfer, one barrier at a time.
    fn branch(&self, w: &mut CodeWriter, target: &BrTarget) {
        let escape = Escape::of(target);
        if let Some((barrier_id, code)) = self.cross_eval_barrier(&escape) {
            self.materialize_escape(w, target);
            w.line(format!(
                "$__tt_out{barrier_id} = {code}; last TTBODY{barrier_id};"
            ));
            return;
        }
        match target {
            BrTarget::Return { values } => self.return_stmt(w, values),
            BrTarget::Label {
                label,
                is_loop,
                assigns,
            } => {
                for (dst, src) in assigns {
                    w.line(format!("{} = {};", temp(*dst), temp(*src)));
                }
                let kw = if *is_loop { "next" } else { "last" };
                w.line(format!("{kw} L{label};"));
            }
        }
    }

    /// Park a tail call for the entry's trampoline, then leave the function.
    /// The argument array is reused rather than rebuilt.
    /// The arguments are already free of calls.
    /// The IR spills an operand with side effects before the instruction.
    /// So nothing between these statements can reach another trampoline and overwrite a slot.
    fn park_tail(&self, w: &mut CodeWriter, target: &str, args: &[String]) {
        self.use_unit("rt/tail_call");
        if args.is_empty() {
            w.line("@{$self->{__ta}} = ();");
        } else {
            w.line(format!("@{{$self->{{__ta}}}} = ({});", args.join(", ")));
        }
        w.line(format!("$self->{{__tf}} = {target};"));
        self.tail_escape(w);
    }

    /// A tail-calling function's dense position in `$self->{__tm}`.
    fn tail_body_slot(&self, func_idx: u32) -> Option<usize> {
        self.tail_callers.iter().position(|f| *f == func_idx)
    }

    /// Leave the function carrying `thunk`, the way `branch` leaves it carrying return values.
    /// Being one value, it crosses each open `try_table`'s `eval` through its outcome table.
    /// It does not leave as a plain `return`, which would only exit the `eval`.
    /// The trampoline that unwraps it sits outside every barrier.
    /// That is what gives a tail call its frame-replacement semantics.
    fn tail_escape(&self, w: &mut CodeWriter) {
        // A zero-value return: the parked call carries the target and the arguments.
        // So nothing travels out with the escape.
        let escape = Escape::Return { count: 0 };
        if let Some((barrier_id, code)) = self.cross_eval_barrier(&escape) {
            w.line(format!(
                "$__tt_out{barrier_id} = {code}; last TTBODY{barrier_id};"
            ));
            return;
        }
        w.line("return;");
    }

    /// Write a deferred escape's operands before it crosses its first `eval` boundary.
    /// For a `Label` target, these are its `assigns`, which are already-materialized temps.
    /// This is the same write `branch`'s direct case makes, only timed earlier.
    /// For a `Return` target, its values go into the function-scoped `$__tt_retN` lexicals.
    /// See `function`'s declaration and `Escape::Return`.
    /// This runs exactly once per escape, at its point of origin.
    /// That point is `branch`, or `emit_classify` for a matched catch clause.
    /// Afterwards an `Escape` may cross further barriers on its way out.
    /// Everywhere it travels is a plain control transfer over these already-written lexicals.
    /// It is never a second render of the original expression.
    fn materialize_escape(&self, w: &mut CodeWriter, target: &BrTarget) {
        match target {
            BrTarget::Label { assigns, .. } => {
                for (dst, src) in assigns {
                    w.line(format!("{} = {};", temp(*dst), temp(*src)));
                }
            }
            BrTarget::Return { values } => {
                for (i, v) in values.iter().enumerate() {
                    w.line(format!("$__tt_ret{i} = {};", self.expr(v)));
                }
            }
        }
    }

    /// Perform an already-materialized `Escape`.
    /// This is either the control transfer itself or one more deferral.
    /// The deferral happens if yet another `try_table` still contains this point.
    /// It works exactly like `branch`'s, but with nothing left to write.
    fn perform_escape(&self, w: &mut CodeWriter, escape: &Escape) {
        if let Some((barrier_id, code)) = self.cross_eval_barrier(escape) {
            w.line(format!(
                "$__tt_out{barrier_id} = {code}; last TTBODY{barrier_id};"
            ));
            return;
        }
        match escape {
            Escape::Return { count } => {
                let names: Vec<String> = (0..*count).map(|i| format!("$__tt_ret{i}")).collect();
                match names.as_slice() {
                    [] => w.line("return;"),
                    [one] => w.line(format!("return {one};")),
                    many => w.line(format!("return ({});", many.join(", "))),
                }
            }
            Escape::Label { label, is_loop } => {
                let kw = if *is_loop { "next" } else { "last" };
                w.line(format!("{kw} L{label};"));
            }
        }
    }

    /// Whether reaching `escape` requires leaving the innermost open `try_table`'s `eval`.
    /// If so, register it in that `try_table`'s outcome table.
    /// Then return its (barrier label id, 1-based outcome code).
    ///
    /// A branch's target is always either the frame it is emitted in or one of its ancestors.
    /// Wasm's structured control flow admits nothing else.
    /// Frame label IDs are assigned in strictly increasing frame-opening order.
    /// So a target opened no later than the barrier is the barrier's own frame or an ancestor.
    /// Such a target has a label id `<= barrier_id` and is outside the `eval`.
    /// A target opened after the barrier is inside its body: still reachable directly.
    /// A `Return` (`Escape::target_label` is `None`) always crosses.
    /// The function frame is beyond every possible barrier.
    fn cross_eval_barrier(&self, escape: &Escape) -> Option<(u32, usize)> {
        let barriers = self.eval_barriers.borrow();
        let (barrier_id, outcomes) = barriers.last()?;
        let crosses = match escape.target_label() {
            None => true,
            Some(l) => l <= *barrier_id,
        };
        if !crosses {
            return None;
        }
        let barrier_id = *barrier_id;
        let code = {
            let mut o = outcomes.borrow_mut();
            o.push(*escape);
            o.len()
        };
        Some((barrier_id, code))
    }

    /// Lower a `try_table`.
    /// The body runs inside `eval`, wrapped once more in the labeled `TTBODY` block.
    /// The outcome template names that block.
    /// Consider a branch that must leave the body (`cross_eval_barrier`, reached through `branch`).
    /// It sets the outcome variable and `last`s *that* label, never the `eval` itself.
    /// It lands right before the reset to outcome 0 that marks ordinary completion.
    /// `$@` is read into a lexical the moment `eval` fails, before anything else can clobber it.
    /// `emit_classify` then classifies it.
    /// An outcome is falling off the body, a matched catch, or a branch that had to leave.
    /// What happens for each outcome is decided once, afterwards, by dispatching on it.
    fn emit_try_table(&self, w: &mut CodeWriter, id: u32, catches: &[CatchClause], body: &[Stmt]) {
        // `catch_ref`/`catch`'s classification needs the exception class.
        // It needs it whether or not this `try_table`'s own body ever constructs one itself.
        // Its tags may be caught from a throw anywhere the shared runtime reaches.
        self.use_unit("rt/wasm_exception");

        assert!(
            !catches.is_empty(),
            "a catchless try_table is folded to a Block by the IR builder"
        );
        // Catch targets are pre-seeded (codes 1..=catches.len(), in clause order).
        // So a crossing branch found while emitting `body` continues the same table.
        // It is numbered from catches.len() + 1.
        let outcomes = RefCell::new(
            catches
                .iter()
                .map(|c| Escape::of(&c.target))
                .collect::<Vec<_>>(),
        );
        self.eval_barriers.borrow_mut().push((id, outcomes));

        w.line(format!("my $__tt_out{id} = 0;"));
        w.line("eval {");
        w.indent();
        w.line(format!("TTBODY{id}: {{"));
        w.indent();
        self.emit_seq(w, body);
        w.line(format!("$__tt_out{id} = 0;"));
        w.dedent();
        w.line("}");
        w.line("1;");
        w.dedent();
        w.line("} or do {");
        w.indent();
        w.line("my $__tt_e = $@;");
        self.emit_classify(w, id, catches);
        w.dedent();
        w.line("};");

        let (_, outcomes) = self
            .eval_barriers
            .borrow_mut()
            .pop()
            .expect("this try_table's own barrier, pushed above");
        for (i, escape) in outcomes.into_inner().iter().enumerate() {
            w.line(format!(
                "{} ($__tt_out{id} == {}) {{",
                if i == 0 { "if" } else { "} elsif" },
                i + 1
            ));
            w.indent();
            self.perform_escape(w, escape);
            w.dedent();
        }
        w.line("}");
    }

    /// The `or do { ... }` classification step, run once `eval` has failed.
    /// `$__tt_e` is a lexical copy of `$@`, taken as the very first thing.
    /// So nothing has a chance to clobber it first.
    ///
    /// A wasm exception is exactly a blessed `WasmException`.
    /// Anything else is re-`die`n so it keeps unwinding.
    /// That covers a trap, the exit object, or a native Perl error.
    /// This makes traps and the exit path structurally uncatchable here.
    /// `try_table` never tests for those classes at all.
    /// Catch clauses are tried in order, and the first match wins.
    /// `Catch`/`CatchRef` compare the tag by reference identity.
    /// Perl's `==` on a blessed hash reference compares addresses.
    /// `CatchAll`/`CatchAllRef` match unconditionally.
    /// A match writes its payload temps and the matching outcome code, but never branches directly.
    /// The payload is the tag's values for a plain catch.
    /// The trailing `_ref` slot gets the exception object itself.
    /// `emit_try_table`'s own dispatch does the branching once this function returns.
    /// It does so uniformly for every outcome, both catches and crossing branches.
    /// A wasm exception that no clause here claims is re-`die`n too, exactly like a trap.
    /// It keeps unwinding.
    fn emit_classify(&self, w: &mut CodeWriter, id: u32, catches: &[CatchClause]) {
        w.line(format!(
            "if (ref($__tt_e) && $__tt_e->isa('{}::WasmException')) {{",
            self.rt_name
        ));
        w.indent();
        for (i, clause) in catches.iter().enumerate() {
            let cond = match clause.tag {
                Some(tag) => format!("$__tt_e->{{tag}} == $self->{{tag{tag}}}"),
                None => "1".to_string(),
            };
            w.line(format!(
                "{} ({cond}) {{",
                if i == 0 { "if" } else { "} elsif" }
            ));
            w.indent();
            for (vi, t) in clause.value_temps.iter().enumerate() {
                if Some(*t) == clause.exn_temp {
                    w.line(format!("{} = $__tt_e;", temp(*t)));
                } else {
                    w.line(format!("{} = $__tt_e->{{values}}[{vi}];", temp(*t)));
                }
            }
            // A catch clause's target never carries `assigns`.
            // The payload already landed directly above.
            // So this only does real work for a `catch $tag 0`-style clause.
            // That is a clause whose target is the function frame.
            // It copies the just-written `value_temps` into `$__tt_retN`.
            self.materialize_escape(w, &clause.target);
            w.line(format!("$__tt_out{id} = {};", i + 1));
            w.dedent();
        }
        w.line("} else {");
        w.indent();
        w.line("die $__tt_e;");
        w.dedent();
        w.line("}");
        w.dedent();
        w.line("} else {");
        w.indent();
        w.line("die $__tt_e;");
        w.dedent();
        w.line("}");
    }

    /// The inline bounds test and access address for a `size`-byte load at `addr + offset`.
    /// A leaf address is duplicated into both.
    /// `offset + size` is then folded into the bounds constant.
    /// Anything else is bound to `$__ma` inside the bounds test.
    /// The read then consumes it immediately, with nothing else evaluating in between.
    /// Address sums cannot wrap: the address is a masked u32 and `offset` is below 2^32.
    /// So both stay inside a 64-bit IV.
    fn load_addr(&self, addr: &Expr, offset: u64, size: u64) -> (String, String) {
        if let Expr::I32Const(v) = addr {
            let base = u64::from(*v) + offset;
            return (
                format!("{} <= length($$__mem)", base + size),
                base.to_string(),
            );
        }
        if is_leaf(addr) {
            let leaf = self.expr(addr);
            let access = if offset == 0 {
                leaf.clone()
            } else {
                format!("({leaf}) + {offset}")
            };
            return (
                format!("({leaf}) + {} <= length($$__mem)", offset + size),
                access,
            );
        }
        self.mem_load_addr_used.set(true);
        let rendered = if offset == 0 {
            self.expr(addr)
        } else {
            format!("{} + {offset}", self.expr(addr))
        };
        (
            format!("($__ma = {rendered}) + {size} <= length($$__mem)"),
            "$__ma".to_string(),
        )
    }

    /// An `Expr::Load` as an inline bounds-tested read of the `$__mem` byte string.
    /// It traps in the untaken branch.
    /// The fast branch always yields a fresh scalar (`unpack`/`vec` return values).
    /// It never yields a plain shared lexical.
    fn load_expr(&self, op: LoadOp, addr: &Expr, offset: u64) -> String {
        use LoadOp::*;
        // Signed narrow loads sign-extend the unsigned read.
        // f32 goes through the bit-exact helper to preserve NaN sign/payload.
        match op {
            I32Load8S => return self.sext_load(I32Load8U, addr, offset, 8, "0xFFFFFFFF"),
            I32Load16S => return self.sext_load(I32Load16U, addr, offset, 16, "0xFFFFFFFF"),
            I64Load8S => return self.sext_load(I64Load8U, addr, offset, 8, "0xFFFFFFFFFFFFFFFF"),
            I64Load16S => {
                return self.sext_load(I64Load16U, addr, offset, 16, "0xFFFFFFFFFFFFFFFF")
            }
            I64Load32S => {
                return self.sext_load(I64Load32U, addr, offset, 32, "0xFFFFFFFFFFFFFFFF")
            }
            F32Load => {
                return format!(
                    "{}({})",
                    self.rt("f32_from_bits"),
                    self.load_expr(I32Load, addr, offset)
                )
            }
            _ => {}
        }
        self.mem_ref_used.set(true);
        let size = match op {
            I32Load | I64Load32U => 4,
            I64Load | F64Load => 8,
            I32Load16U | I64Load16U => 2,
            I32Load8U | I64Load8U => 1,
            I32Load8S | I32Load16S | I64Load8S | I64Load16S | I64Load32S | F32Load => {
                unreachable!("rewritten to the unsigned read above")
            }
        };
        let (bounds, a) = self.load_addr(addr, offset, size);
        let read = match op {
            I32Load | I64Load32U => format!("unpack('V', substr($$__mem, {a}, 4))"),
            I64Load => format!("unpack('Q<', substr($$__mem, {a}, 8))"),
            // pack/unpack 'd' is a byte copy, so NaN payloads survive.
            F64Load => format!("unpack('d<', substr($$__mem, {a}, 8))"),
            I32Load16U | I64Load16U => format!("unpack('v', substr($$__mem, {a}, 2))"),
            I32Load8U | I64Load8U => format!("vec($$__mem, {a}, 8)"),
            _ => unreachable!("size match above already excluded these"),
        };
        format!(
            "({bounds} ? {read} : {}('out of bounds memory access'))",
            self.rt("trap")
        )
    }

    /// A signed narrow load: the unsigned inline read wrapped in `Rt::sext`.
    fn sext_load(
        &self,
        unsigned: LoadOp,
        addr: &Expr,
        offset: u64,
        bits: u32,
        mask: &str,
    ) -> String {
        format!(
            "{}({}, {bits}, {mask})",
            self.rt("sext"),
            self.load_expr(unsigned, addr, offset)
        )
    }

    /// A `Stmt::Store` as an inline write to the `$__mem` byte string.
    /// The write sits behind a trap-if-out-of-bounds statement.
    /// Wasm evaluates the address, then the value, then traps.
    /// A non-leaf value must be computed before the bounds test, so it is bound to `$__mv` first.
    /// A leaf cannot trap and is duplicated instead.
    /// The store address binds `$__msa`, not `$__ma`.
    /// A non-leaf store value may contain loads.
    /// Those reuse `$__ma` temporarily after the store address was bound.
    /// The value is reduced once.
    /// A full-width store writes its masked value as is.
    /// A narrow store reduces the value to its width, so the value's own mask may go.
    fn store_stmt(&self, w: &mut CodeWriter, op: StoreOp, addr: &Expr, value: &Expr, offset: u64) {
        use StoreOp::*;
        self.mem_ref_used.set(true);
        let size: u64 = match op {
            I32Store | I64Store32 | F32Store => 4,
            I64Store | F64Store => 8,
            I32Store16 | I64Store16 => 2,
            I32Store8 | I64Store8 => 1,
        };
        let (guard_sum, a) = if let Expr::I32Const(v) = addr {
            let base = u64::from(*v) + offset;
            ((base + size).to_string(), base.to_string())
        } else if is_leaf(addr) {
            let leaf = self.expr(addr);
            let access = if offset == 0 {
                leaf.clone()
            } else {
                format!("({leaf}) + {offset}")
            };
            (format!("({leaf}) + {}", offset + size), access)
        } else {
            self.mem_store_addr_used.set(true);
            let rendered = if offset == 0 {
                self.expr(addr)
            } else {
                format!("{} + {offset}", self.expr(addr))
            };
            w.line(format!("$__msa = {rendered};"));
            (format!("$__msa + {size}"), "$__msa".to_string())
        };
        let v = if is_leaf(value) {
            self.expr(value)
        } else {
            self.mem_store_value_used.set(true);
            let rendered = match op {
                I32Store | I64Store | F32Store | F64Store => self.expr(value),
                I64Store32 | I32Store16 | I64Store16 | I32Store8 | I64Store8 => self.reduced(value),
            };
            w.line(format!("$__mv = {rendered};"));
            "$__mv".to_string()
        };
        w.line(format!(
            "{}('out of bounds memory access') if {guard_sum} > length($$__mem);",
            self.rt("trap")
        ));
        let write = match op {
            I32Store => format!("substr($$__mem, {a}, 4, pack('V', {v}));"),
            I64Store32 => format!("substr($$__mem, {a}, 4, pack('V', {v} & 0xFFFFFFFF));"),
            I64Store => format!("substr($$__mem, {a}, 8, pack('Q<', {v}));"),
            I32Store16 | I64Store16 => format!("substr($$__mem, {a}, 2, pack('v', {v} & 0xFFFF));"),
            I32Store8 | I64Store8 => format!("vec($$__mem, {a}, 8) = {v} & 0xFF;"),
            // pack 'd' is a byte copy, so NaN payloads survive.
            F64Store => format!("substr($$__mem, {a}, 8, pack('d<', {v}));"),
            // The bit-exact helper preserves NaN sign/payload.
            F32Store => format!(
                "substr($$__mem, {a}, 4, pack('V', {}({v}) & 0xFFFFFFFF));",
                self.rt("f32_bits")
            ),
        };
        w.line(write);
    }

    /// `expr` with its exact stored value, as an observing consumer reads it.
    /// Examples are a call argument, a comparison operand, a memory address, and a local store.
    fn expr(&self, expr: &Expr) -> String {
        self.expr_in(expr, MaskContext::Masked)
    }

    /// `expr` for a consumer that reduces it modulo its width at once.
    /// Those are the narrow stores, the `copy` and `fill` units, and a kept shift-count reduction.
    fn reduced(&self, expr: &Expr) -> String {
        self.expr_in(expr, MaskContext::Reducing)
    }

    /// `ctx` is the consumer's view of the value.
    /// A site's own result mask is skipped where the shared analysis allows it.
    /// The analysis runs on [`IntModel::Perl`], which keeps every exposed value an exact integer.
    fn expr_in(&self, expr: &Expr, ctx: MaskContext) -> String {
        match expr {
            Expr::I32Const(v) => v.to_string(),
            Expr::I64Const(v) => v.to_string(),
            Expr::F32Const(bits) => {
                let v = f32::from_bits(*bits);
                if v.is_finite() {
                    perl_float(v as f64)
                } else {
                    format!("{}(0x{bits:x})", self.rt("f32_from_bits"))
                }
            }
            Expr::F64Const(bits) => {
                let v = f64::from_bits(*bits);
                if v.is_finite() {
                    perl_float(v)
                } else {
                    format!("{}(0x{bits:x})", self.rt("f64_from_bits"))
                }
            }
            Expr::Temp(t) => temp(*t),
            Expr::LocalGet(idx) => format!("$l{idx}"),
            Expr::GlobalGet(idx) => format!("$self->{{g{idx}}}{{value}}"),
            // `eqz` of something already emitted as a Perl boolean.
            // It reads the wasm 0/1 straight off that boolean.
            // It does not materialize the operand's own 0/1 first and test it.
            Expr::Un(UnOp::I32Eqz | UnOp::I64Eqz, a) if is_boolean(a) => {
                format!("({} ? 0 : 1)", self.cond(a))
            }
            Expr::Un(op, a) => {
                let ra = self.expr_in(a, un_operand_context(*op));
                self.un(*op, &ra, elision().elides_mask(expr, ctx))
            }
            Expr::Bin(op, a, b) if float_inline_op(*op).is_some() => self.float_fast(*op, a, b),
            Expr::Bin(op, a, b) => self.bin_expr(expr, *op, a, b, ctx),
            Expr::Load { op, addr, offset } => self.load_expr(*op, addr, *offset),
            Expr::Select { cond, then, els } => {
                format!(
                    "({} ? {} : {})",
                    self.cond(cond),
                    self.expr(then),
                    self.expr(els)
                )
            }
            Expr::MemorySize => {
                self.use_unit("memory/size");
                "$self->{memory}->size()".to_string()
            }
        }
    }

    /// The integer binary operation `expr` (`op` of `a` and `b`) consumed in `ctx`.
    fn bin_expr(&self, expr: &Expr, op: BinOp, a: &Expr, b: &Expr, ctx: MaskContext) -> String {
        if matches!(op, BinOp::I32And | BinOp::I64And) {
            if let Some((e, c)) = fold_and_chain(a, b) {
                return format!("({} & {c})", self.reduced(e));
            }
        }
        if let Some((ra, rb)) = self.eq_rewrite_operands(op, a, b) {
            return self.bin(op, &ra, &rb, false);
        }
        let el = elision();
        let elide = el.elides_mask(expr, ctx);
        let ra = self.expr_in(a, el.operand_context(op, 0, b, ctx));
        let rb = match shift_width(op) {
            Some(bits) => match self.shift_count(b, bits) {
                Some(rb) => rb,
                None => return unshifted(op, ra, elide),
            },
            None => self.expr_in(b, el.operand_context(op, 1, a, ctx)),
        };
        self.bin(op, &ra, &rb, elide)
    }

    /// A shift count, reduced modulo the width as wasm requires ([`ShiftCountMode`]).
    /// - A constant folds at conversion time.
    /// - A provably in-range count is emitted as its masked rendering alone.
    /// - Anything else is emitted under `& (bits - 1)`.
    /// - `None` is a constant that reduces to 0, so the site is the shifted operand.
    fn shift_count(&self, b: &Expr, bits: u32) -> Option<String> {
        Some(match elision().shift_count_mode(b, bits) {
            ShiftCountMode::Identity => return None,
            ShiftCountMode::Constant(c) => c.to_string(),
            ShiftCountMode::InRange => self.expr(b),
            ShiftCountMode::Masked => format!("({} & {})", self.reduced(b), bits - 1),
        })
    }

    /// `e != 0`: the test for a value that is not already a Perl boolean.
    /// A mask site where exactly one raw value masks to 0 compares unmasked against that value.
    /// See [`Elision::eq_const_rewrite`].
    fn nonzero_test(&self, e: &Expr) -> String {
        match elision().eq_const_rewrite(e, 0) {
            Some((x, ctx, t)) => format!("({}) != {t}", self.expr_in(x, ctx)),
            None => format!("({}) != 0", self.expr(e)),
        }
    }

    /// The negation of [`Gen::nonzero_test`].
    fn zero_test(&self, e: &Expr) -> String {
        match elision().eq_const_rewrite(e, 0) {
            Some((x, ctx, t)) => format!("({}) == {t}", self.expr_in(x, ctx)),
            None => format!("({}) == 0", self.expr(e)),
        }
    }

    /// The rendered operands of an integer equality whose one side is a constant.
    /// They exist when the shared analysis shows exactly one raw value of the other side.
    /// That value is the only one that masks to the constant.
    /// `None` renders both sides exact.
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
        let (x, ctx, t) = elision().eq_const_rewrite(e, c)?;
        Some((self.expr_in(x, ctx), t.to_string()))
    }

    /// `expr` in a condition context, as a Perl boolean.
    ///
    /// A wasm comparison yields the i32 0 or 1.
    /// Every conditional context then compares that against 0.
    /// So the lowering built a conditional expression only to reverse it one operation later.
    /// Emitting the comparison as a Perl boolean drops both the conditional and the test.
    /// The operands are untouched, so a signed view still goes through `Rt::s32`/`Rt::s64`.
    /// Anything else keeps the `!= 0` test.
    /// (Ported from the Ruby backend, #122.)
    fn cond(&self, e: &Expr) -> String {
        match e {
            // `eqz` in boolean context is the negation of its operand's own test.
            Expr::Un(UnOp::I32Eqz | UnOp::I64Eqz, a) => self.not_cond(a),
            Expr::Bin(op, a, b) => match signed_view_rel_op(*op) {
                Some(rel) => {
                    let (ra, rb) = self
                        .eq_rewrite_operands(*op, a, b)
                        .unwrap_or_else(|| (self.expr(a), self.expr(b)));
                    self.rel(rel, &ra, &rb)
                }
                None => self.nonzero_test(e),
            },
            _ => self.nonzero_test(e),
        }
    }

    /// The negation of [`cond`]: `e` is zero.
    /// A comparison is negated as a whole rather than by flipping its operator.
    /// Flipping would be wrong for floats.
    /// Both `x < y` and `x >= y` are false when either is NaN.
    fn not_cond(&self, e: &Expr) -> String {
        match e {
            // Two negations cancel.
            Expr::Un(UnOp::I32Eqz | UnOp::I64Eqz, a) => self.cond(a),
            Expr::Bin(op, ..) if signed_view_rel_op(*op).is_some() => {
                format!("!({})", self.cond(e))
            }
            _ => self.zero_test(e),
        }
    }

    /// A comparison as a Perl boolean, from a `rel_op` mapping and the already rendered operands.
    fn rel(&self, (r, sign): (&str, Option<&str>), a: &str, b: &str) -> String {
        match sign {
            None => format!("({a}) {r} ({b})"),
            Some(sign) => {
                let f = self.rt(sign);
                format!("{f}({a}) {r} {f}({b})")
            }
        }
    }

    /// `elide_mask` skips the result mask of `wrap`.
    fn un(&self, op: UnOp, a: &str, elide_mask: bool) -> String {
        use UnOp::*;
        match op {
            I32Eqz | I64Eqz => format!("(({a}) == 0 ? 1 : 0)"),
            I32Clz => format!("{}({a})", self.rt("i32_clz")),
            I32Ctz => format!("{}({a})", self.rt("i32_ctz")),
            I64Clz => format!("{}({a})", self.rt("i64_clz")),
            I64Ctz => format!("{}({a})", self.rt("i64_ctz")),
            I32Popcnt | I64Popcnt => format!("{}({a})", self.rt("popcnt")),
            F32Abs => format!("{}({a})", self.rt("f32_abs")),
            F32Neg => format!("{}({a})", self.rt("f32_neg")),
            F64Abs => format!("{}({a})", self.rt("f64_abs")),
            F64Neg => format!("{}({a})", self.rt("f64_neg")),
            F32Ceil | F64Ceil => format!("{}({a})", self.rt("fceil")),
            F32Floor | F64Floor => format!("{}({a})", self.rt("ffloor")),
            F32Trunc | F64Trunc => format!("{}({a})", self.rt("ftrunc")),
            F32Nearest | F64Nearest => format!("{}({a})", self.rt("fnearest")),
            F32Sqrt => format!("{}({}({a}))", self.rt("f32"), self.rt("fsqrt")),
            F64Sqrt => format!("{}({a})", self.rt("fsqrt")),
            I32WrapI64 if elide_mask => a.to_string(),
            I32WrapI64 => format!("(({a}) & 0xFFFFFFFF)"),
            I32TruncF32S | I32TruncF64S => format!("{}({a})", self.rt("i32_trunc_s")),
            I32TruncF32U | I32TruncF64U => format!("{}({a})", self.rt("i32_trunc_u")),
            I64TruncF32S | I64TruncF64S => format!("{}({a})", self.rt("i64_trunc_s")),
            I64TruncF32U | I64TruncF64U => format!("{}({a})", self.rt("i64_trunc_u")),
            I32TruncSatF32S | I32TruncSatF64S => format!("{}({a})", self.rt("i32_trunc_sat_s")),
            I32TruncSatF32U | I32TruncSatF64U => format!("{}({a})", self.rt("i32_trunc_sat_u")),
            I64TruncSatF32S | I64TruncSatF64S => format!("{}({a})", self.rt("i64_trunc_sat_s")),
            I64TruncSatF32U | I64TruncSatF64U => format!("{}({a})", self.rt("i64_trunc_sat_u")),
            I64ExtendI32S => format!("{}({a})", self.rt("i64_extend_i32_s")),
            I64ExtendI32U => a.to_string(),
            F32ConvertI32S => format!("{}(0.0 + {}({a}))", self.rt("f32"), self.rt("s32")),
            F32ConvertI32U => format!("{}(0.0 + {a})", self.rt("f32")),
            F32ConvertI64S => format!("{}({}({a}))", self.rt("cvt_f32_i"), self.rt("s64")),
            F32ConvertI64U => format!("{}({a})", self.rt("cvt_f32_i")),
            F64ConvertI32S => format!("(0.0 + {}({a}))", self.rt("s32")),
            F64ConvertI32U => format!("(0.0 + {a})"),
            F64ConvertI64S => format!("{}({}({a}))", self.rt("cvt_f64_i"), self.rt("s64")),
            F64ConvertI64U => format!("{}({a})", self.rt("cvt_f64_i")),
            F32DemoteF64 => format!("{}({a})", self.rt("f32_demote")),
            F64PromoteF32 => format!("{}({a})", self.rt("f64_promote")),
            I32ReinterpretF32 => format!("{}({a})", self.rt("i32_reinterpret_f32")),
            I64ReinterpretF64 => format!("{}({a})", self.rt("i64_reinterpret_f64")),
            F32ReinterpretI32 => format!("{}({a})", self.rt("f32_reinterpret_i32")),
            F64ReinterpretI64 => format!("{}({a})", self.rt("f64_reinterpret_i64")),
            I32Extend8S => format!("{}({a})", self.rt("i32_extend8_s")),
            I32Extend16S => format!("{}({a})", self.rt("i32_extend16_s")),
            I64Extend8S => format!("{}({a})", self.rt("i64_extend8_s")),
            I64Extend16S => format!("{}({a})", self.rt("i64_extend16_s")),
            I64Extend32S => format!("{}({a})", self.rt("i64_extend32_s")),
        }
    }

    /// `b` of a shift is its count, already reduced by [`Gen::shift_count`].
    /// `elide_mask` skips the result mask of `add`, `sub`, and `shl`; see [`Gen::expr_in`].
    fn bin(&self, op: BinOp, a: &str, b: &str, elide_mask: bool) -> String {
        use BinOp::*;
        let mask32 = |e: String| mask_unless(elide_mask, e, "0xFFFFFFFF");
        let mask64 = |e: String| mask_unless(elide_mask, e, "0xFFFFFFFFFFFFFFFF");
        // A comparison is a Perl boolean.
        // Outside condition position it needs the conditional back to the i32 0 or 1 wasm expects.
        // See `cond`.
        if let Some(rel) = signed_view_rel_op(op) {
            return format!("({} ? 1 : 0)", self.rel(rel, a, b));
        }
        match op {
            // i32 sums stay well inside the NV-exact range.
            // So plain arithmetic plus a mask is exact.
            // Products are not, hence the helper.
            I32Add => mask32(format!("({a}) + ({b})")),
            I32Sub => mask32(format!("({a}) - ({b})")),
            I32Mul => format!("{}({a}, {b})", self.rt("i32_mul")),
            I64Add => format!("{}({a}, {b})", self.rt("i64_add")),
            I64Sub => format!("{}({a}, {b})", self.rt("i64_sub")),
            I64Mul => format!("{}({a}, {b})", self.rt("i64_mul")),
            I32DivS => format!("{}({a}, {b})", self.rt("i32_div_s")),
            I32DivU => format!("{}({a}, {b})", self.rt("i32_div_u")),
            I32RemS => format!("{}({a}, {b})", self.rt("i32_rem_s")),
            I32RemU => format!("{}({a}, {b})", self.rt("i32_rem_u")),
            I64DivS => format!("{}({a}, {b})", self.rt("i64_div_s")),
            I64DivU => format!("{}({a}, {b})", self.rt("i64_div_u")),
            I64RemS => format!("{}({a}, {b})", self.rt("i64_rem_s")),
            I64RemU => format!("{}({a}, {b})", self.rt("i64_rem_u")),
            I32And | I64And => format!("(({a}) & ({b}))"),
            I32Or | I64Or => format!("(({a}) | ({b}))"),
            I32Xor | I64Xor => format!("(({a}) ^ ({b}))"),
            I32Shl => mask32(format!("({a}) << {b}")),
            I32ShrU => format!("(({a}) >> {b})"),
            I32ShrS => format!("{}({a}, {b})", self.rt("i32_shr_s")),
            // UV << wraps modulo 2^64 (measured), so the mask is enough.
            I64Shl => mask64(format!("({a}) << {b}")),
            I64ShrU => format!("(({a}) >> {b})"),
            I64ShrS => format!("{}({a}, {b})", self.rt("i64_shr_s")),
            I32Rotl => format!("{}({a}, {b})", self.rt("i32_rotl")),
            I32Rotr => format!("{}({a}, {b})", self.rt("i32_rotr")),
            I64Rotl => format!("{}({a}, {b})", self.rt("i64_rotl")),
            I64Rotr => format!("{}({a}, {b})", self.rt("i64_rotr")),
            // Float division stays a helper call because Perl dies on `x / 0.0`.
            // `float_fast` renders `add`/`sub`/`mul`, so they never reach here.
            F32Div => format!("{}({}({a}, {b}))", self.rt("f32"), self.rt("fdiv")),
            F64Div => format!("{}({a}, {b})", self.rt("fdiv")),
            F32Add | F32Sub | F32Mul | F64Add | F64Sub | F64Mul => {
                unreachable!("op {op:?} is a float fast-path op, rendered by `float_fast`")
            }
            F32Min | F64Min => format!("{}({a}, {b})", self.rt("fmin")),
            F32Max | F64Max => format!("{}({a}, {b})", self.rt("fmax")),
            F32Copysign => format!("{}({a}, {b})", self.rt("f32_copysign")),
            F64Copysign => format!("{}({a}, {b})", self.rt("f64_copysign")),
            _ => unreachable!("op {op:?} is a comparison, rendered by `rel`"),
        }
    }

    /// The inline fast path for float `add`/`sub`/`mul`: native operation plus a pack round-trip.
    /// The round-trip restores IEEE rounding.
    /// Perl's operators take an integer fast path.
    /// That path keeps integer exactness beyond double precision and drops -0.0.
    /// The runtime helper is the fallback for the results the inline form cannot finish.
    /// The f64 test must be exactly `!= 0.0`.
    /// Only an exact-zero result needs the helper's operand-sign fix.
    /// A NaN result passes the test and stays inline (pack 'd' copies its bytes unchanged).
    /// The f32 test adds `$__ft - $__ft == 0`, which is false exactly for NaN and infinity.
    /// So NaN payloads and the pack-'f' overflow clamp stay in `Rt::f32`.
    fn float_fast(&self, op: BinOp, a: &Expr, b: &Expr) -> String {
        let (sym, helper, f32_round) = float_inline_op(op).expect("caller matched a fast-path op");
        self.float_temp_used.set(true);
        // The fallback branch re-evaluates only lexicals and leaves.
        // `Expr` trees contain no calls and no side effects, so a leaf re-evaluation is sound.
        // A non-leaf operand's binding nests inside the arithmetic.
        // It never sits behind the comma operator.
        // These expressions land in list contexts.
        // There, a comma expression in parentheses would flatten into multiple arguments.
        let h = 1 + fdepth(a).max(fdepth(b));
        let operand = |side: &str, e: &Expr| {
            let rendered = self.expr(e);
            if is_leaf(e) {
                (rendered.clone(), rendered)
            } else {
                self.float_pair_height
                    .set(self.float_pair_height.get().max(h));
                let lexical = format!("$__f{side}{h}");
                (format!("({lexical} = {rendered})"), lexical)
            }
        };
        let (a_inline, a_fallback) = operand("a", a);
        let (b_inline, b_fallback) = operand("b", b);
        // The fast branch yields `$__ft + 0`, never the plain lexical.
        // In a list (a call's arguments), Perl aliases each element to the yielded scalar.
        // The alias holds until the callee copies `@_`.
        // So a later fast-path expression in the list would overwrite an earlier plain `$__ft`.
        // The copy is exact for every value the branch can yield.
        // `x + 0 == x` bit-for-bit except for -0.0 and signaling NaN.
        // The zero test excludes -0.0.
        // The arithmetic already quieted any NaN result.
        if f32_round {
            format!(
                "(($__ft = unpack('f<', pack('f<', {a_inline} {sym} {b_inline}))) != 0.0 && $__ft - $__ft == 0 ? $__ft + 0 : {}({}({a_fallback}, {b_fallback})))",
                self.rt("f32"),
                self.rt(helper)
            )
        } else {
            format!(
                "(($__ft = unpack('d<', pack('d<', {a_inline} {sym} {b_inline}))) != 0.0 ? $__ft + 0 : {}({a_fallback}, {b_fallback}))",
                self.rt(helper)
            )
        }
    }
}

/// The float operations with an inline fast path (`float_fast`).
/// Each entry has the Perl operator and the runtime fallback helper.
/// It also says whether the result re-rounds to f32.
fn float_inline_op(op: BinOp) -> Option<(&'static str, &'static str, bool)> {
    use BinOp::*;
    match op {
        F32Add => Some(("+", "fadd", true)),
        F32Sub => Some(("-", "fsub", true)),
        F32Mul => Some(("*", "fmul", true)),
        F64Add => Some(("+", "fadd", false)),
        F64Sub => Some(("-", "fsub", false)),
        F64Mul => Some(("*", "fmul", false)),
        _ => None,
    }
}

/// The bound guard of the shared mask analysis, the same as Ruby's and Python's.
/// An exposed value stays inside it, so a sum of two stays inside Perl's exact `[-2^63, 2^63)`.
const ELISION_LIMIT: i128 = 1 << 62;

/// The shared mask analysis on Perl's integers, with no variables tracked.
fn elision() -> Elision {
    Elision::none_in(IntModel::Perl, ELISION_LIMIT)
}

/// The shift `op` of the rendered operand `a` by a count that reduces to 0.
/// See [`ShiftCountMode::Identity`].
fn unshifted(op: BinOp, a: String, elide_mask: bool) -> String {
    match op {
        BinOp::I32Shl if !elide_mask => format!("(({a}) & 0xFFFFFFFF)"),
        BinOp::I64Shl if !elide_mask => format!("(({a}) & 0xFFFFFFFFFFFFFFFF)"),
        _ => a,
    }
}

/// `e` under `& mask`, or in parentheses alone when the mask is skipped.
fn mask_unless(elide: bool, e: String, mask: &str) -> String {
    if elide {
        format!("({e})")
    } else {
        format!("(({e}) & {mask})")
    }
}

/// Whether an operand's text is duplicated into multiple emission sites.
/// One site is a float fast path's fallback branch.
/// Another is a memory access's bounds test plus read or write.
/// Such an operand must be pure and cheap to re-evaluate.
/// Anything else is bound to a lexical instead.
/// So nested chains cannot grow the output exponentially.
fn is_leaf(e: &Expr) -> bool {
    matches!(
        e,
        Expr::I32Const(_)
            | Expr::I64Const(_)
            | Expr::F32Const(_)
            | Expr::F64Const(_)
            | Expr::Temp(_)
            | Expr::LocalGet(_)
            | Expr::GlobalGet(_)
    )
}

/// The `$__fa{h}`/`$__fb{h}` pair height of a float fast-path node.
/// It is one above everything the node contains.
/// A node binds its pair at its own height.
/// Every float node strictly contains its operands.
/// So whatever runs after a binding writes only lower-numbered pairs.
/// That includes the second operand's own bindings.
/// The bound value then survives to the fallback.
fn fdepth(e: &Expr) -> u32 {
    match e {
        Expr::Bin(op, a, b) if float_inline_op(*op).is_some() => 1 + fdepth(a).max(fdepth(b)),
        Expr::Bin(_, a, b) => fdepth(a).max(fdepth(b)),
        Expr::Un(_, a) => fdepth(a),
        Expr::Load { addr, .. } => fdepth(addr),
        Expr::Select { cond, then, els } => fdepth(cond).max(fdepth(then)).max(fdepth(els)),
        Expr::I32Const(_)
        | Expr::I64Const(_)
        | Expr::F32Const(_)
        | Expr::F64Const(_)
        | Expr::Temp(_)
        | Expr::LocalGet(_)
        | Expr::GlobalGet(_)
        | Expr::MemorySize => 0,
    }
}

/// A Perl float literal that round-trips to the same double.
/// `{:?}` on f64 gives the shortest round-tripping decimal.
/// Perl's (correctly rounded) string->NV conversion parses it back exactly.
/// Non-finite values never reach here.
fn perl_float(v: f64) -> String {
    format!("{v:?}")
}

fn assign_results(results: &[Temp], call: String) -> String {
    match results {
        [] => format!("{call};"),
        [r] => format!("{} = {call};", temp(*r)),
        rs => {
            let names = rs.iter().map(|r| temp(*r)).collect::<Vec<_>>().join(", ");
            format!("({names}) = {call};")
        }
    }
}

/// Whether `stmts` contains a `br_table`.
/// A `br_table` needs the per-function `$_bt` selector variable declared.
fn seq_has_br_table(stmts: &[Stmt]) -> bool {
    Stmt::any(stmts, &mut |stmt| matches!(stmt, Stmt::BrTable { .. }))
}

/// Whether `stmts` contains a `try_table`.
/// A `try_table` needs the function-scoped `$__tt_retN` escape lexicals declared.
/// See `Escape::Return` and `materialize_escape`.
fn seq_has_try_table(stmts: &[Stmt]) -> bool {
    Stmt::any(stmts, &mut |stmt| matches!(stmt, Stmt::TryTable { .. }))
}

/// Codegen-shape test for the label lowering.
/// Multi-level branches must come out as direct `last`/`next` on Perl labels.
/// No flag-variable chain (Ruby's `__br`) may come back in.
#[cfg(test)]
mod branch_shape {
    use super::*;

    fn generate(wat: &str) -> String {
        let bytes = wat::parse_str(wat).expect("valid wat");
        let module = dewasm_core::build_module(&bytes).expect("buildable module");
        let (source, _) = generate_package_with_units(
            &module,
            "Shape",
            &RuntimeLinkage::Alias("Rt".to_string()),
            false,
        )
        .expect("generates");
        source
    }

    #[test]
    fn multi_level_br_uses_labels() {
        let source = generate(
            r#"(module
              (func (export "f") (param i32) (result i32)
                (local i32)
                (block $outer
                  (block $inner
                    (loop $l
                      (br_if $outer (i32.eq (local.get 0) (i32.const 1)))
                      (br_if $inner (i32.eq (local.get 0) (i32.const 2)))
                      (local.set 0 (i32.sub (local.get 0) (i32.const 1)))
                      (br $l)))
                  (local.set 1 (i32.const 7)))
                (local.get 1)))"#,
        );
        assert!(source.contains(": while (1) {"), "loop frame:\n{source}");
        assert!(source.contains("next L"), "loop back-edge:\n{source}");
        let lasts = source.matches("last L").count();
        assert!(lasts >= 3, "multi-level exits (got {lasts}):\n{source}");
        // No flag-variable chain (Ruby's or Python's schemes must not reappear).
        assert!(!source.contains("__br"), "flag cascade leaked:\n{source}");
        assert!(!source.contains("$_br"), "flag register leaked:\n{source}");
    }

    #[test]
    fn br_table_dispatches_to_labels() {
        let source = generate(
            r#"(module
              (func (export "f") (param i32) (result i32)
                (block $a
                  (block $b
                    (block $c
                      (br_table $a $b $c (local.get 0)))
                    (return (i32.const 2)))
                  (return (i32.const 1)))
                (i32.const 0)))"#,
        );
        assert!(source.contains("$_bt == 0"), "dispatch:\n{source}");
        assert!(source.matches("last L").count() >= 3, "targets:\n{source}");
    }

    #[test]
    fn depth_accounting_is_frame_weighted() {
        // A fat frame must weigh in proportionally (1 + 32/8 = 5 here).
        // Unbounded recursion with page-sized locals then traps in ~LIMIT/weight frames.
        // It does not hold LIMIT full frames on the heap.
        // See issue #75 and the specification's `skip-stack-guard-page`.
        // A small frame stays weight 1.
        let source = generate(
            r#"(module
              (func (export "fat")
                (local i64) (local i64) (local i64) (local i64)
                (local i64) (local i64) (local i64) (local i64)
                (local i64) (local i64) (local i64) (local i64)
                (local i64) (local i64) (local i64) (local i64)
                (local i64) (local i64) (local i64) (local i64)
                (local i64) (local i64) (local i64) (local i64)
                (local i64) (local i64) (local i64) (local i64)
                (local i64) (local i64) (local i64) (local i64))
              (func (export "slim") (result i32) (i32.const 0)))"#,
        );
        assert!(source.contains("::DEPTH + 5;"), "fat weight:\n{source}");
        assert!(source.contains("::DEPTH + 1;"), "slim weight:\n{source}");
    }
}

/// Codegen-shape test for the float fast path.
/// `add`/`sub`/`mul` must come out inline (native operation plus pack round-trip).
/// The runtime helper must appear only in the fallback branch.
/// A non-leaf operand must be bound to a height-numbered lexical.
#[cfg(test)]
mod float_shape {
    use super::*;

    fn generate(wat: &str) -> String {
        let bytes = wat::parse_str(wat).expect("valid wat");
        let module = dewasm_core::build_module(&bytes).expect("buildable module");
        let (source, _) = generate_package_with_units(
            &module,
            "Shape",
            &RuntimeLinkage::Alias("Rt".to_string()),
            false,
        )
        .expect("generates");
        source
    }

    #[test]
    fn f64_add_is_inline_with_helper_fallback() {
        let source = generate(
            r#"(module
              (func (export "f") (param f64 f64) (result f64)
                (f64.add (local.get 0) (local.get 1))))"#,
        );
        assert!(source.contains("my $__ft;"), "scratch decl:\n{source}");
        assert!(
            source.contains("unpack('d<', pack('d<', $l0 + $l1))"),
            "inline round-trip:\n{source}"
        );
        assert!(
            source.contains("!= 0.0 ? $__ft + 0 : Rt::fadd($l0, $l1))"),
            "helper fallback in ternary position:\n{source}"
        );
    }

    #[test]
    fn f32_mul_guards_nan_and_infinity() {
        let source = generate(
            r#"(module
              (func (export "f") (param f32 f32) (result f32)
                (f32.mul (local.get 0) (local.get 1))))"#,
        );
        assert!(
            source.contains("unpack('f<', pack('f<', $l0 * $l1))"),
            "inline round-trip:\n{source}"
        );
        assert!(
            source.contains("$__ft - $__ft == 0 ? $__ft + 0 : Rt::f32(Rt::fmul($l0, $l1))"),
            "NaN/infinity fallback:\n{source}"
        );
    }

    #[test]
    fn nested_operand_binds_height_lexical() {
        // The outer add sits at height 2, since its operand is itself a float fast-path node.
        // So its non-leaf operand binds pair 2, and the declaration covers pairs 1 and 2.
        let source = generate(
            r#"(module
              (func (export "f") (param f64 f64 f64) (result f64)
                (f64.add (f64.add (local.get 0) (local.get 1)) (local.get 2))))"#,
        );
        assert!(
            source.contains("my ($__fa1, $__fb1, $__fa2, $__fb2);"),
            "pair decls:\n{source}"
        );
        assert!(source.contains("($__fa2 = "), "operand binding:\n{source}");
        assert!(
            source.contains("Rt::fadd($__fa2, $l2)"),
            "fallback reads the bound lexical:\n{source}"
        );
    }
}

/// Codegen-shape test for inline linear memory.
/// Loads and stores must come out as direct `unpack`/`substr`/`vec` accesses.
/// Those access the `$__mem` byte-string reference behind an inline bounds test.
/// They must never come out as `Rt::Memory` method calls.
/// NaN-sensitive f32 loads must stay on the software bit path.
#[cfg(test)]
mod memory_shape {
    use super::*;

    fn generate(wat: &str) -> String {
        let bytes = wat::parse_str(wat).expect("valid wat");
        let module = dewasm_core::build_module(&bytes).expect("buildable module");
        let (source, _) = generate_package_with_units(
            &module,
            "Shape",
            &RuntimeLinkage::Alias("Rt".to_string()),
            false,
        )
        .expect("generates");
        source
    }

    #[test]
    fn i32_load_is_inline_with_folded_bounds() {
        let source = generate(
            r#"(module
              (memory 1)
              (func (export "f") (param i32) (result i32)
                (i32.load offset=16 (local.get 0))))"#,
        );
        assert!(
            source.contains("my $__mem = \\$self->{memory}{data};"),
            "mem ref decl:\n{source}"
        );
        assert!(
            source.contains("($l0) + 20 <= length($$__mem)"),
            "folded bounds constant:\n{source}"
        );
        assert!(
            source.contains("unpack('V', substr($$__mem, ($l0) + 16, 4))"),
            "inline read:\n{source}"
        );
        assert!(!source.contains("->i32_load"), "method call:\n{source}");
    }

    #[test]
    fn i32_store8_writes_vec_behind_trap() {
        let source = generate(
            r#"(module
              (memory 1)
              (func (export "f") (param i32 i32)
                (i32.store8 (local.get 0) (local.get 1))))"#,
        );
        let trap = source
            .find("Rt::trap('out of bounds memory access') if ($l0) + 1 > length($$__mem);")
            .expect("inline trap statement");
        let write = source
            .find("vec($$__mem, $l0, 8) = $l1 & 0xFF;")
            .expect("inline vec write");
        assert!(trap < write, "trap precedes the write:\n{source}");
        assert!(!source.contains("->i32_store8"), "method call:\n{source}");
    }

    #[test]
    fn nested_load_address_binds_lexical() {
        let source = generate(
            r#"(module
              (memory 1)
              (func (export "f") (param i32) (result i32)
                (i32.load (i32.load (local.get 0)))))"#,
        );
        assert!(source.contains("my $__ma;"), "address decl:\n{source}");
        assert!(source.contains("($__ma = "), "address binding:\n{source}");
        assert!(
            source.contains("unpack('V', substr($$__mem, $__ma, 4))"),
            "read of the bound address:\n{source}"
        );
    }

    #[test]
    fn f32_load_keeps_the_bit_path() {
        let source = generate(
            r#"(module
              (memory 1)
              (func (export "f") (param i32) (result f32)
                (f32.load (local.get 0))))"#,
        );
        assert!(
            source.contains("Rt::f32_from_bits(("),
            "software bit path around the inline read:\n{source}"
        );
        assert!(
            source.contains("unpack('V', substr($$__mem, $l0, 4))"),
            "inline i32 read inside:\n{source}"
        );
    }

    #[test]
    fn i32_store_value_is_reduced_once() {
        let source = generate(
            r#"(module
              (memory 1)
              (func (export "f") (param i32)
                (i32.store (local.get 0) (i32.add (local.get 0) (i32.const 1)))))"#,
        );
        assert!(
            source.contains("$__mv = ((($l0) + (1)) & 0xFFFFFFFF);"),
            "masked value:\n{source}"
        );
        assert!(
            source.contains("pack('V', $__mv)"),
            "write with no second reduction:\n{source}"
        );
    }

    #[test]
    fn narrow_store_value_drops_its_own_mask() {
        let source = generate(
            r#"(module
              (memory 1)
              (func (export "f") (param i32)
                (i32.store8 (local.get 0) (i32.add (local.get 0) (i32.const 1)))))"#,
        );
        assert!(
            source.contains("$__mv = (($l0) + (1));"),
            "unmasked value:\n{source}"
        );
        assert!(
            source.contains("vec($$__mem, $l0, 8) = $__mv & 0xFF;"),
            "the write reduces:\n{source}"
        );
    }

    #[test]
    fn copy_and_fill_operands_are_unmasked() {
        let source = generate(
            r#"(module
              (memory 1)
              (func (export "f") (param i32 i32)
                (memory.copy (i32.add (local.get 0) (i32.const 4)) (local.get 1) (i32.const 8))
                (memory.fill (i32.sub (local.get 0) (i32.const 4)) (local.get 1) (i32.const 8))))"#,
        );
        assert!(
            source.contains("$self->{memory}->copy((($l0) + (4)), $l1, 8);"),
            "copy call:\n{source}"
        );
        assert!(
            source.contains("$self->{memory}->fill((($l0) - (4)), $l1, 8);"),
            "fill call:\n{source}"
        );
    }
}

/// Codegen-shape test for shift counts and result masks.
/// Both go through the shared mask analysis on `IntModel::Perl`.
#[cfg(test)]
mod mask_shape {
    use super::*;

    fn generate(body: &str) -> String {
        let wat = format!("(module (func (export \"f\") (param i32 i32 i64) (result i32) {body}))");
        let bytes = wat::parse_str(wat).expect("valid wat");
        let module = dewasm_core::build_module(&bytes).expect("buildable module");
        let (source, _) = generate_package_with_units(
            &module,
            "Shape",
            &RuntimeLinkage::Alias("Rt".to_string()),
            false,
        )
        .expect("generates");
        source
    }

    #[test]
    fn constant_count_folds() {
        let source = generate("(i32.shl (local.get 0) (i32.const 35))");
        assert!(
            source.contains("return ((($l0) << 3) & 0xFFFFFFFF);"),
            "folded count:\n{source}"
        );
    }

    #[test]
    fn count_that_folds_to_zero_removes_the_shift() {
        let source = generate("(i32.shr_s (local.get 0) (i32.const 32))");
        assert!(source.contains("return $l0;"), "no shift:\n{source}");
        assert!(!source.contains("i32_shr_s"), "no helper:\n{source}");
    }

    #[test]
    fn in_range_count_keeps_no_reduction() {
        let source = generate("(i32.shr_u (local.get 0) (i32.and (local.get 1) (i32.const 31)))");
        assert!(
            source.contains("return (($l0) >> (($l1) & (31)));"),
            "single reduction:\n{source}"
        );
    }

    #[test]
    fn other_count_is_reduced_at_the_site() {
        let source = generate("(i32.shr_s (local.get 0) (i32.sub (local.get 1) (i32.const 1)))");
        assert!(
            source.contains("Rt::i32_shr_s($l0, ((($l1) - (1)) & 31))"),
            "reduced unmasked count:\n{source}"
        );
    }

    #[test]
    fn an_add_operand_drops_its_mask() {
        let source = generate("(i32.add (i32.sub (local.get 0) (i32.const 48)) (local.get 1))");
        assert!(
            source.contains("return ((((($l0) - (48))) + ($l1)) & 0xFFFFFFFF);"),
            "inner site unmasked:\n{source}"
        );
    }

    #[test]
    fn a_bitwise_operand_under_an_add_keeps_its_mask() {
        let source = generate(
            "(i32.add (i32.or (i32.sub (local.get 0) (local.get 1)) (local.get 1)) (i32.const 5))",
        );
        assert!(
            source.contains("((($l0) - ($l1)) & 0xFFFFFFFF)"),
            "masked difference:\n{source}"
        );
    }

    #[test]
    fn a_shift_of_a_difference_under_an_add_keeps_its_mask() {
        let source = generate(
            "(i32.add (i32.shl (i32.sub (local.get 0) (local.get 1)) (i32.const 2)) (local.get 1))",
        );
        assert!(
            source.contains("(((($l0) - ($l1))) << 2) & 0xFFFFFFFF)"),
            "masked shift of the unmasked difference:\n{source}"
        );
    }

    #[test]
    fn an_i64_shift_has_no_mask() {
        let source = generate("(i32.wrap_i64 (i64.shl (local.get 2) (i64.const 3)))");
        assert!(
            source.contains("return (((($l2) << 3)) & 0xFFFFFFFF);"),
            "only the wrap masks:\n{source}"
        );
    }

    #[test]
    fn a_zero_test_compares_against_the_single_raw_candidate() {
        let source = generate(
            "(if (result i32) (i32.sub (local.get 0) (i32.const 1)) \
             (then (i32.const 7)) (else (i32.const 9)))",
        );
        assert!(
            source.contains("if (($l0) != 1) {"),
            "rewritten test:\n{source}"
        );
    }
}

/// Lint for the runtime units.
/// Every reference a unit body makes to another unit must be declared in its `# requires:` header.
/// Mirrors the Ruby/Python units lint, adjusted for Perl syntax.
/// That syntax covers `Rt::name(...)` calls and `'Rt::Class'` names.
/// It also covers `$self->name(...)` calls to related units within a scope's package.
#[cfg(test)]
mod units {
    use super::*;
    use std::collections::BTreeSet;
    use std::io::Write as _;

    use regex::Regex;

    #[test]
    fn all_units_bundle() {
        bundler().bundle_all(0).expect("full bundle resolves");
    }

    /// The whole runtime bundle must be valid Perl: `perl -c` the full bundle.
    /// This is the interpreted-language counterpart of the compiled backends' compile check.
    /// Fail-loud on a missing `perl`.
    #[test]
    fn full_bundle_is_valid_perl() {
        let perl = find_perl()
            .expect("perl >= 5.26 with 64-bit IVs/NVs not found on PATH: see docs/testing.md");
        let bundle = format!(
            "{}package main;\n1;\n",
            bundler().bundle_all(0).expect("full bundle resolves")
        );
        let dir = std::env::temp_dir();
        let path = dir.join(format!("dewasm-perl-bundle-{}.pl", std::process::id()));
        let mut f = std::fs::File::create(&path).expect("write temp bundle");
        f.write_all(bundle.as_bytes()).expect("write temp bundle");
        drop(f);
        let out = std::process::Command::new(&perl)
            .arg("-c")
            .arg(&path)
            .output()
            .expect("run perl -c");
        let _ = std::fs::remove_file(&path);
        assert!(
            out.status.success(),
            "perl -c rejected the runtime bundle:\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    fn declared_requires_cover_references() {
        let b = bundler();
        let unit_ids: BTreeSet<&str> = b.units().map(|u| u.id.as_str()).collect();

        // `Rt::name(` function calls and `Rt::Name` class references (in strings or arrow calls).
        let rt_ref = Regex::new(r"Rt::([A-Za-z_]\w*)").unwrap();
        // One `sibling_calls` matcher per unit name (`$self->name(`), compiled once.
        let sibling_calls: Vec<(&str, Regex)> = unit_ids
            .iter()
            .map(|id| {
                let name = id.split('/').nth(1).unwrap();
                let re = Regex::new(&format!(r"\$self->{}\(", regex::escape(name))).unwrap();
                (*id, re)
            })
            .collect();

        let mut problems = Vec::new();
        for unit in b.units() {
            let scope = unit.id.split('/').next().unwrap();
            let declared: BTreeSet<&str> = unit.requires.iter().map(|s| s.as_str()).collect();
            let mut demand = |dep: String, what: &str| {
                if dep == unit.id || declared.contains(dep.as_str()) {
                    return;
                }
                // Scope preludes are implicit.
                if dep.ends_with("/_package") {
                    return;
                }
                problems.push(format!(
                    "{}: uses {what} but does not require {dep}",
                    unit.id
                ));
            };

            let code: String = unit
                .body
                .lines()
                .filter(|l| !l.trim_start().starts_with('#'))
                .collect::<Vec<_>>()
                .join("\n");

            for cap in rt_ref.captures_iter(&code) {
                let name = &cap[1];
                let dep = if name.chars().next().unwrap().is_lowercase() {
                    format!("rt/{name}")
                } else {
                    match name {
                        "Trap" => "rt/trap".to_string(),
                        "Exit" => "rt/exit".to_string(),
                        "LinkError" => "rt/link_error".to_string(),
                        "Tag" => "rt/tag".to_string(),
                        "WasmException" => "rt/wasm_exception".to_string(),
                        "Memory" => "memory/_package".to_string(),
                        "Table" => "table/_package".to_string(),
                        "Global" => "global/_package".to_string(),
                        "WASI" => continue,
                        // Root-prelude package variables, always available.
                        "DEPTH" | "LIMIT" => continue,
                        other => panic!("{}: unknown runtime reference Rt::{other}", unit.id),
                    }
                };
                demand(dep, &format!("Rt::{name}"));
            }

            for (sibling, re) in &sibling_calls {
                let Some(name) = sibling.strip_prefix(&format!("{scope}/")) else {
                    continue;
                };
                if name.starts_with('_') || *sibling == unit.id {
                    continue;
                }
                if re.is_match(&code) {
                    demand(sibling.to_string(), &format!("$self->{name}(...)"));
                }
            }
        }
        assert!(
            problems.is_empty(),
            "unit dependency drift:\n{}",
            problems.join("\n")
        );
    }
}
