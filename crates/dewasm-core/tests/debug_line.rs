//! Core coverage for DWARF `.debug_line` source back-mapping.
//! The optional `BuildOptions::debug_line` flag produces [`ir::Stmt::SourceLine`] markers.
//! They are resolved through the interned [`ir::Module::debug_files`].
//! The default build stays marker-free.
//!
//! The module is `cowsay-debug.wasm`, the `-g -O1` build the cowsay.wasm release ships.
//! setup.sh fetches it into the cache at a fixed version, so its line table is fixed too.
//! It checks the one calibration constant this feature has: the DWARF address base.
//! The markers of two short functions must land on their exact source lines.
//! A wrong base shifts those lines or drops the markers, so this test fails for any miscalibration.

use std::path::{Path, PathBuf};

use dewasm_core::ir::{SourcePos, Stmt};
use dewasm_core::{build_module_with_options, BuildOptions};

/// Cached `cowsay-debug.wasm`; a missing cache fails loud with a set-up instruction, never skips.
fn cowsay_debug_bytes() -> Vec<u8> {
    let path: PathBuf =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/apps/cache/cowsay-debug.wasm");
    std::fs::read(&path).unwrap_or_else(|e| {
        panic!(
            "cowsay-debug not cached ({}, {e}): run examples/apps/setup.sh (see docs/testing.md)",
            path.display()
        )
    })
}

/// The `[Stmt::SourceLine]` positions anywhere in the body of the function named `name`.
/// The name comes from the module's `name` section.
/// Nested statements are included.
/// The toolchain decides how much of a function's control flow nests.
/// The positions are `(file_path, line, col)` in walk order.
fn source_positions<'m>(
    module: &'m dewasm_core::ir::Module,
    name: &str,
) -> Vec<(&'m str, u32, u32)> {
    let n_imported = module.imported_funcs.len() as u32;
    let idx = module
        .func_names
        .iter()
        .find_map(|(idx, n)| (n == name).then_some(*idx))
        .unwrap_or_else(|| panic!("cowsay-debug has no function named `{name}`"));
    assert!(idx >= n_imported, "`{name}` is an imported function");
    let func = &module.funcs[(idx - n_imported) as usize];
    let mut positions = Vec::new();
    Stmt::any(&func.body, &mut |s| {
        if let Stmt::SourceLine(SourcePos { file, line, col }) = s {
            positions.push((module.debug_files[*file as usize].as_str(), *line, *col));
        }
        false
    });
    positions
}

/// Any `SourceLine` marker anywhere in the module (nested statements included).
fn has_any_source_line(stmts: &[Stmt]) -> bool {
    Stmt::any(stmts, &mut |s| matches!(s, Stmt::SourceLine(_)))
}

#[test]
fn debug_line_disabled_by_default_is_marker_free() {
    let bytes = cowsay_debug_bytes();
    let module = build_module_with_options(&bytes, &BuildOptions::default()).unwrap();
    assert!(
        module.debug_files.is_empty(),
        "default build must not populate debug_files"
    );
    for func in &module.funcs {
        assert!(
            !has_any_source_line(&func.body),
            "default build must emit no SourceLine markers"
        );
    }
}

#[test]
fn debug_line_interns_the_source_files() {
    let bytes = cowsay_debug_bytes();
    let module = build_module_with_options(&bytes, &BuildOptions { debug_line: true }).unwrap();
    for source in ["cowsay.c", "width.c", "alloc.c"] {
        assert!(
            module.debug_files.iter().any(|f| f.ends_with(source)),
            "debug_files should intern {source}, got {:?}",
            module.debug_files
        );
    }
}

#[test]
fn debug_line_calibration_pins_source_lines() {
    let bytes = cowsay_debug_bytes();
    let module = build_module_with_options(&bytes, &BuildOptions { debug_line: true }).unwrap();

    // Each list is the marker lines of a function in walk order, from that function's file.
    // A base shifted by 1 or 5 bytes in either direction changes both lists.
    // `free` is the one-line function on line 53 of `alloc.c`.
    // `match_lit` spans lines 474 to 479 of `cowsay.c`, and its `return 1;` on 478 has no marker.
    // Its `local.tee` on 475 stores a load from 476, so that statement maps to the load's 476.
    for (name, file, expected) in [
        ("free", "alloc.c", &[53][..]),
        (
            "match_lit",
            "cowsay.c",
            &[474, 476, 475, 476, 476, 477, 479][..],
        ),
    ] {
        let positions = source_positions(&module, name);
        let lines: Vec<u32> = positions.iter().map(|&(_, line, _)| line).collect();
        assert!(
            positions.iter().all(|&(f, _, _)| f.ends_with(file)),
            "{name}'s markers should all point into {file}, got {positions:?}"
        );
        assert_eq!(
            lines, expected,
            "{name}'s marker lines differ; the DWARF address base may be miscalibrated"
        );
    }
}
