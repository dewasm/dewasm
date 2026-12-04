//! `cargo xtask update-support-docs`: rendering for `docs/support.md`.
//! The support matrix is rendered from the code's own declarations.
//! So the document cannot drift from reality.
//! `cargo xtask update-support-docs` writes the rendered output to disk.
//! The compare-only `support_docs_in_sync` unit test below fails while that file is out of date.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use dewasm_backend::{Backend, SupportStatus, WASI_PREVIEW1_FUNCTIONS};
use dewasm_backend_awk::AwkBackend;
use dewasm_backend_bash::BashBackend;
use dewasm_backend_codon::CodonBackend;
use dewasm_backend_elisp::ElispBackend;
use dewasm_backend_go::GoBackend;
use dewasm_backend_java::JavaBackend;
use dewasm_backend_jq::JqBackend;
use dewasm_backend_perl::PerlBackend;
use dewasm_backend_python::PythonBackend;
use dewasm_backend_ruby::RubyBackend;
use dewasm_backend_spinel::SpinelBackend;
use dewasm_backend_vim9::Vim9Backend;
use dewasm_core::feature::Feature;

/// The features a backend can meaningfully differ on.
/// Those are everything the core IR accepts unconditionally and leaves to each backend.
/// Each backend rejects or implements them.
/// The core rejects the remaining `Feature` variants for every backend.
/// Those are SIMD, reference types, the component model, and so on.
/// A per-backend row for them would always read "unsupported" and says nothing.
const IN_SCOPE_FEATURES: &[Feature] = &[
    Feature::ImportedGlobals,
    Feature::ImportedMemories,
    Feature::ImportedTables,
    Feature::MultipleTables,
    Feature::TableBulkOps,
    Feature::Floats,
    Feature::ExceptionHandling,
    Feature::TailCall,
];

/// `update-support-docs`: renders `docs/support.md` and writes it to disk.
pub fn update() -> anyhow::Result<()> {
    let path = support_docs_path();
    let rendered = render_support_docs();
    std::fs::write(&path, &rendered)?;
    println!("wrote {} ({} bytes)", path.display(), rendered.len());
    Ok(())
}

fn support_docs_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/support.md")
}

fn render_support_docs() -> String {
    let backends: Vec<&dyn Backend> = vec![
        &RubyBackend,
        &BashBackend,
        &PythonBackend,
        &PerlBackend,
        &GoBackend,
        &JavaBackend,
        &CodonBackend,
        &SpinelBackend,
        &ElispBackend,
        &Vim9Backend,
        &AwkBackend,
        &JqBackend,
    ];

    let mut out = String::new();
    out.push_str("# Backend Support Matrix\n\n");
    out.push_str(
        "<!-- AUTO-GENERATED from the backend declarations; do not edit by hand. Regenerate: cargo xtask update-support-docs -->\n\n",
    );
    out.push_str(
        "The specification harness allows a skipped test only for a feature not `Supported` here.\nAn unattributable failure is treated as a bug.\nFlipping a feature to supported turns its remaining skips into hard failures until the tests pass.\n\n",
    );

    let feature_cell =
        |backend: &&dyn Backend, feature: Feature| match backend.feature_status(feature) {
            SupportStatus::Supported => "✅".to_string(),
            SupportStatus::Partial(note) => format!("🟡 {note}"),
            SupportStatus::Unsupported => "❌".to_string(),
        };

    out.push_str("## Features\n\n");
    out.push_str(
        "These are the features a backend can meaningfully differ on.\nThe core rejects every other `Feature` variant for every backend.\n\n",
    );
    let mut header = String::from("| Feature ");
    let mut rule = String::from("| --- ");
    for backend in &backends {
        let _ = write!(header, "| `{}` ", backend.name());
        rule.push_str("| --- ");
    }
    let _ = writeln!(out, "{header}|\n{rule}|");
    for feature in IN_SCOPE_FEATURES {
        let mut row = format!("| {} ", feature.title());
        for backend in &backends {
            let _ = write!(row, "| {} ", feature_cell(backend, *feature));
        }
        let _ = writeln!(out, "{row}|");
    }

    out.push_str("\n## WASI Preview 1\n\n");
    out.push_str(
        "The table is derived from the runtime units.\nAn unimplemented function resolves to a stub that returns `ENOSYS`.\n`—` marks the functions out of scope: the socket functions and `proc_raise`.\nNo toolchain output calls them.\n\n",
    );
    let mut header = String::from("| Function ");
    let mut rule = String::from("| --- ");
    for backend in &backends {
        let _ = write!(header, "| `{}` ", backend.name());
        rule.push_str("| --- ");
    }
    let _ = writeln!(out, "{header}|\n{rule}|");
    for (name, in_scope) in WASI_PREVIEW1_FUNCTIONS {
        if !in_scope {
            let mut row = format!("| `{name}` ");
            for _ in &backends {
                row.push_str("| — ");
            }
            let _ = writeln!(out, "{row}|");
            continue;
        }
        let mut row = format!("| `{name}` ");
        for backend in &backends {
            let status = if backend.has_wasi_p1(name) {
                "✅"
            } else {
                "❌ (ENOSYS)"
            };
            let _ = write!(row, "| {status} ");
        }
        let _ = writeln!(out, "{row}|");
    }

    out
}

#[cfg(test)]
mod tests {
    use super::{render_support_docs, support_docs_path};

    #[test]
    fn support_docs_in_sync() {
        let path = support_docs_path();
        let rendered = render_support_docs();
        let current = std::fs::read_to_string(&path).unwrap_or_default();
        assert!(
            current == rendered,
            "docs/support.md is out of sync with the code's support declarations.\n\
             Regenerate with: cargo xtask update-support-docs"
        );
    }
}
