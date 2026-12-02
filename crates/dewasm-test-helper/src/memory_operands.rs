//! Memory operand semantics observed through the generated code of every backend.
//! A backend may hand a memory unit an operand its unit reduces itself.
//! Then only running the code shows whether the reduction happens before the bounds check.

use dewasm_backend::Mode;

use crate::backend::BackendUnderTest;
use crate::fixtures::{convert, examples_dir};

/// Run the memory-operand-wrap case (`memory_operand_wrap_e2e!`).
/// It converts `memory_operand_wrap.wat` in *standalone* mode and runs it.
/// The fixture's `memory.copy`/`memory.fill` operands are sums past 2^32 and a difference below 0.
/// Wasm reduces each one modulo 2^32: the sums land in bounds, and the difference must trap.
/// The fixture checks the in-bounds results itself, writes "ok", and then runs the trapping copy.
/// So "ok" on standard output and a trap's exit code, 134, together are the only passing result.
/// No glue: the fixture checks itself.
pub fn run_memory_operand_wrap(lang: &dyn BackendUnderTest) {
    let src = convert(
        lang.backend(),
        &examples_dir().join("memory_operand_wrap.wat"),
        Mode::Standalone,
        "memory_operand_wrap",
    );
    let output = lang.run(&src, &[], "");
    assert_eq!(
        output.status.code(),
        Some(134),
        "memory_operand_wrap under {}: exit code \
         (1 = the copy, 2 = the fill, 3 = the negative destination did not trap)\n{}",
        lang.name(),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "ok\n",
        "memory_operand_wrap under {}: stdout (missing means an in-bounds case trapped)",
        lang.name()
    );
}
