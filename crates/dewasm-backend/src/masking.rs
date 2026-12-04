//! Mask elision for the backends that store integers masked-unsigned.
//!
//! The stored representation masks every integer to its width.
//! Each wrapping operation re-masks its result.
//! That is often double work.
//! Some consumers read their operand only modulo 2^32 or 2^64.
//! Examples are a wrapping add's operand and a shift count.
//! Such a consumer cannot observe the high bits its own mask throws away.
//!
//! - [`MaskContext`] names the consumption contexts.
//! - [`bin_operand_context`] and [`un_operand_context`] form one table.
//!   It lists which operands an operation reads modularly.
//! - [`elides_mask`] is the guard.
//!   Two things decide whether a backend may skip a site's own result mask.
//!   Those are the consumer's context and the interval bound.
//! - [`Elision`] extends the same guard across statements with a per-function dataflow.
//!   The dataflow lets a local or temp store an unmasked value when every read of it is modular.
//!   The free functions below are its no-variables form.
//! - [`fold_and_chain`] folds the constants of an AND chain at conversion time.
//! - [`eq_const_rewrite`] drops the mask of a site compared for equality against a constant.
//!   It does so when exactly one raw value in the interval masks to the constant.
//! - [`shift_count_mode`] is the count-position counterpart.
//!   The `& (width - 1)` a backend emits on a shift count implements wasm's semantic reduction.
//!   It folds for a constant count, and a constant that reduces to 0 removes the shift.
//!   It drops when the count's exact rendering provably sits in range.
//!
//! Soundness rests on the targets' integers being arbitrary-precision two's complement.
//! Ruby and Python are such targets.
//! Perl is not, so the analysis takes an [`IntModel`] that describes Perl's integers.
//! Three facts make it sound:
//!
//! - An unmasked value is congruent to the masked value modulo 2^w.
//! - Every modular consumer preserves that congruence.
//!   A bitwise operator reads a negative operand as its infinite two's-complement form.
//!   So `(x - y) & 0xffffffff` is the correct wrap of a negative difference.
//! - Every non-modular consumer either sits behind a kept mask or reads a variable.
//!   All of that variable's stores are masked.
//!
//! A mask whose raw interval already sits inside `[0, 2^w)` is the identity on the exact value.
//! So it drops in every context.

use std::collections::BTreeMap;

/// The integer semantics of the target a backend emits.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum IntModel {
    /// Arbitrary-precision two's complement: Ruby and Python.
    Unbounded,
    /// Perl's 64-bit integers, outside `use integer`.
    ///
    /// `+` and `-` are exact while the result stays in `[-2^63, 2^64)`; past that it is a float.
    /// The bound guard keeps every exposed value inside the limit, so their sums stay exact.
    /// `&`, `|`, `^`, and `<<` read their operands as 64-bit unsigned words.
    /// So their result is the two's-complement result modulo 2^64, in `[0, 2^64)`.
    /// A negative or wrapped result is then a different number, though a congruent one.
    /// The analysis bounds such a result as `[0, 2^64)`, which is never within the limit.
    /// Under a modular consumer, a bitwise operator's operands render masked.
    /// Its result would otherwise reach a `+` near 2^64 and lose bits as a float.
    /// Only a reducing consumer reads that result through a mask of its own.
    /// The backend emits `mul`, the i64 `add`/`sub`, and `shr_s` through masking helpers.
    /// So those carry no mask the analysis could skip.
    /// The helpers use `use integer`, which wraps modulo 2^64, so their operands may be unmasked.
    Perl,
}

use dewasm_core::ir::{BinOp, BrTarget, Expr, Func, LoadOp, Stmt, Temp, UnOp, ValType};

/// How a consumer reads an integer operand.
///
/// - `Masked`: it observes the exact stored value.
/// - `Modular`: it reads only the value's congruence class modulo the type width.
///   So an unmasked operand serves.
/// - `Reducing`: it additionally reduces what it is handed.
///   The reduction is at least as strong as the operand's own mask would be.
///   Examples are a bitwise AND with a constant operand and the single-candidate equality of
///   [`eq_const_rewrite`].
///   So the operand's mask drops with no bound guard.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MaskContext {
    Masked,
    Modular,
    Reducing,
}

/// The context in which `op` consumes its operand `k` (0-based).
/// The other operand is `sibling`, and `op`'s own result is consumed in `ctx`.
///
/// An operation with its own result mask reads its operands modularly regardless of `ctx`.
/// Those operations are wrapping `add`/`sub`/`mul`, `shl`, and the wrap.
/// The site's mask restores the invariant even when its own elision guard fails.
///
/// A shift count is read through the semantic `& (w - 1)`, so it is modular for every shift.
/// A backend that renders counts through [`shift_count_mode`] consults that instead.
/// The reason is that a skipped count reduction demands the `Masked` context.
///
/// An AND whose other operand is a constant reduces this operand into `[0, constant]` itself.
/// This holds because every IR constant sits inside its width.
/// In every `ctx`, that is at least as strong a reduction as the operand's own mask.
///
/// Other bitwise operators have no mask and pass `ctx` through, except for a reducing consumer.
/// A reducing consumer weakens to `Modular`: it reduces the operator's result.
/// That result needs only congruent operands.
/// But the raw operands feed the operator itself, so the bound guard must still hold for them.
///
/// Everything else observes the exact value.
/// That covers comparisons, division, signed and unsigned views, addresses, and helper calls.
pub fn bin_operand_context(op: BinOp, k: usize, sibling: &Expr, ctx: MaskContext) -> MaskContext {
    use BinOp::*;
    match op {
        I32Add | I32Sub | I32Mul | I64Add | I64Sub | I64Mul | I32Shl | I64Shl => {
            MaskContext::Modular
        }
        // The shifted value's high bits are observed exactly; the count is not.
        I32ShrU | I32ShrS | I64ShrU | I64ShrS => {
            if k == 1 {
                MaskContext::Modular
            } else {
                MaskContext::Masked
            }
        }
        I32And | I64And if int_const(sibling).is_some() => MaskContext::Reducing,
        I32And | I32Or | I32Xor | I64And | I64Or | I64Xor => match ctx {
            MaskContext::Reducing => MaskContext::Modular,
            _ => ctx,
        },
        _ => MaskContext::Masked,
    }
}

/// The [`bin_operand_context`] counterpart for unary operations.
/// Only the wrap consumes modularly (its result mask keeps the low 32 bits either way).
pub fn un_operand_context(op: UnOp) -> MaskContext {
    match op {
        UnOp::I32WrapI64 => MaskContext::Modular,
        _ => MaskContext::Masked,
    }
}

/// [`Elision::elides_mask`] with no variables tracked.
/// Every local and temp read counts as its full masked width.
/// So the guard holds only from the expression tree itself.
pub fn elides_mask(e: &Expr, ctx: MaskContext, limit: i128) -> bool {
    Elision::none(limit).elides_mask(e, ctx)
}

/// Whether a site may render unmasked when consumed in `ctx`.
/// The site has raw interval `raw` under a `bits`-wide mask.
///
/// An interval inside `[0, 2^bits)` makes the mask the identity on the exact value.
/// Then the mask drops in every context.
/// A modular consumer needs only congruence, but elision must stay strictly profitable.
/// The exposed value must provably stay in `[-limit, limit)`.
/// Elision never trades a cheap mask for bignum arithmetic.
/// A reducing consumer hands the raw value to nothing but its own reduction.
/// The mask's presence would not weaken that reduction, so no guard applies.
fn may_skip_mask(raw: Bound, bits: u32, ctx: MaskContext, limit: i128) -> bool {
    raw.is_masked_range(bits)
        || match ctx {
            MaskContext::Masked => false,
            MaskContext::Modular => raw.within(limit),
            MaskContext::Reducing => true,
        }
}

/// How a backend renders a shift count.
/// wasm reduces the count modulo the shift width.
/// The `& (bits - 1)` a backend emits implements that reduction.
/// It is dropped exactly when the reduction is provably the identity on the rendered value.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ShiftCountMode {
    /// A constant count that reduces to 0: the shift returns its operand.
    /// Emit the operand in the context [`bin_operand_context`] gives it, with no shift operator.
    /// A `shl` keeps its result mask decision.
    /// A signed right shift emits its `Masked` operand with no signed view and no result mask.
    Identity,
    /// A constant count, already reduced modulo the width to `1..bits`: emit the value as is.
    Constant(u32),
    /// The count's `Masked` rendering provably sits in `0..bits`: emit that rendering as is.
    InRange,
    /// Emit the count's `Modular` rendering under `& (bits - 1)`.
    Masked,
}

/// [`ShiftCountMode`] for the count `e` of a `bits`-wide shift.
/// It follows the elision policy of [`elides_mask`] with the same `limit`.
///
/// The emitted `& (bits - 1)` is congruence-preserving.
/// So a kept reduction takes the count's `Modular` rendering.
/// Skipping it hands the rendered value straight to the target's shift operator.
/// That operator observes the exact count.
/// A negative or out-of-range count would shift the wrong way or too far.
/// So the in-range proof is judged on the `Masked` rendering.
/// An `InRange` site must then emit that rendering.
pub fn shift_count_mode(e: &Expr, bits: u32, limit: i128) -> ShiftCountMode {
    Elision::none(limit).shift_count_mode(e, bits)
}

/// The width `op` reduces its shift count modulo.
/// It covers the shifts whose count reduction sits at the call site.
/// `rotl`/`rotr` reduce inside their runtime helpers.
pub fn shift_width(op: BinOp) -> Option<u32> {
    use BinOp::*;
    match op {
        I32Shl | I32ShrS | I32ShrU => Some(32),
        I64Shl | I64ShrS | I64ShrU => Some(64),
        _ => None,
    }
}

/// Everything the interval analysis tracks is clamped to this magnitude.
/// It is far beyond any elision limit.
/// It is small enough that saturating i128 arithmetic on two clamped bounds cannot wrap.
const CEILING: i128 = 1 << 100;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Bound {
    lo: i128,
    hi: i128,
}

impl Bound {
    fn new(lo: i128, hi: i128) -> Bound {
        Bound {
            lo: lo.clamp(-CEILING, CEILING),
            hi: hi.clamp(-CEILING, CEILING),
        }
    }

    fn exact(v: i128) -> Bound {
        Bound::new(v, v)
    }

    /// The full masked range of a `bits`-wide value: `[0, 2^bits)`.
    fn masked(bits: u32) -> Bound {
        Bound {
            lo: 0,
            hi: (1i128 << bits) - 1,
        }
    }

    fn union(self, o: Bound) -> Bound {
        Bound {
            lo: self.lo.min(o.lo),
            hi: self.hi.max(o.hi),
        }
    }

    fn within(self, limit: i128) -> bool {
        self.lo >= -limit && self.hi < limit
    }

    fn is_masked_range(self, bits: u32) -> bool {
        self.lo >= 0 && self.hi < (1i128 << bits)
    }
}

/// Which of one function's locals and temps may store an unmasked value.
/// Each comes with the interval its stored values stay in.
///
/// A variable qualifies when the analysis proves two things.
///
/// Every read of it is modular.
/// A modular read is one of these:
///
/// - an operand position the consumption table clears;
/// - an operand a memory unit reduces itself (a load or store address, a stored value);
/// - a `memory.copy` or `memory.fill` operand, which its unit reduces the same way;
/// - a copy into another qualifying variable.
///
/// Some positions do not qualify: a comparison, a division, a signed or unsigned view.
/// Nor do a call argument, a return, a global set, or any position the model does not cover.
/// That keeps the function boundary (decision 2's ABI) and every helper call masked.
/// A function parameter is defined by the caller at full masked width.
///
/// And its interval converges within `limit`.
/// Each definition's bound is joined to a fixed point.
/// That bound is the expression bound with qualifying variables read at their current intervals.
/// An external definition, such as a call result, counts at full masked width.
/// A loop-carried definition whose unmasked updates compound past the limit returns to must-mask.
/// It keeps its masks.
pub struct Elision {
    model: IntModel,
    limit: i128,
    locals: BTreeMap<u32, Bound>,
    temps: BTreeMap<Temp, Bound>,
}

impl Elision {
    /// The empty analysis: no variable is tracked, so only within-tree elision applies.
    pub fn none(limit: i128) -> Elision {
        Elision::none_in(IntModel::Unbounded, limit)
    }

    /// [`Elision::none`] for a target whose integers follow `model`.
    pub fn none_in(model: IntModel, limit: i128) -> Elision {
        Elision {
            model,
            limit,
            locals: BTreeMap::new(),
            temps: BTreeMap::new(),
        }
    }

    /// The [`bin_operand_context`] of the target's integer model.
    /// Under [`IntModel::Perl`], a bitwise operator under a modular consumer gets masked operands.
    pub fn operand_context(
        &self,
        op: BinOp,
        k: usize,
        sibling: &Expr,
        ctx: MaskContext,
    ) -> MaskContext {
        use BinOp::*;
        let base = bin_operand_context(op, k, sibling, ctx);
        let bitwise = matches!(op, I32And | I64And | I32Or | I64Or | I32Xor | I64Xor);
        // A constant AND yields `Reducing`; only the passed-through `Modular` changes.
        if self.model == IntModel::Perl
            && bitwise
            && ctx == MaskContext::Modular
            && base == MaskContext::Modular
        {
            MaskContext::Masked
        } else {
            base
        }
    }

    /// [`ShiftCountMode`] for the count `e` of a `bits`-wide shift.
    /// See the free [`shift_count_mode`].
    pub fn shift_count_mode(&self, e: &Expr, bits: u32) -> ShiftCountMode {
        if matches!(e, Expr::I32Const(_) | Expr::I64Const(_)) {
            return match count_bound(e, bits).0 {
                0 => ShiftCountMode::Identity,
                c => ShiftCountMode::Constant(c),
            };
        }
        let b = self.bound(e, bits, MaskContext::Masked);
        if b.lo >= 0 && b.hi < i128::from(bits) {
            ShiftCountMode::InRange
        } else {
            ShiftCountMode::Masked
        }
    }

    /// Run the dataflow over `func`.
    /// `params` are the function's parameter types, indexed below its declared locals.
    pub fn analyze(params: &[ValType], func: &Func, limit: i128) -> Elision {
        let mut el = Elision::none(limit);
        for (i, ty) in params.iter().chain(&func.locals).enumerate() {
            if int_bits(*ty).is_some() {
                el.locals.insert(i as u32, Bound::exact(0));
            }
        }
        for t in &func.temps {
            if int_bits(t.ty).is_some() {
                el.temps.insert(*t, Bound::exact(0));
            }
        }
        // Returning a variable to must-mask turns its stores back into masked observation roots.
        // Those roots can remove further variables.
        // So both halves rerun until neither changes anything.
        loop {
            qualify(&mut el, func);
            if solve(&mut el, params, func) == 0 {
                break;
            }
        }
        el
    }

    /// Whether stores to local `idx` may render their value in modular context.
    /// Such stores have no store mask of their own.
    pub fn unmasked_local(&self, idx: u32) -> bool {
        self.locals.contains_key(&idx)
    }

    /// The [`Elision::unmasked_local`] counterpart for temps.
    pub fn unmasked_temp(&self, t: Temp) -> bool {
        self.temps.contains_key(&t)
    }

    /// Whether `e`'s own result mask may be skipped when its consumer reads it in `ctx`.
    /// `e` must carry a mask of its own.
    /// The interval of the value it exposes unmasked decides per [`may_skip_mask`].
    /// Tracked variables are read at their analyzed intervals.
    /// `limit` is the backend's unboxed-integer bound (Ruby: `1 << 62`).
    pub fn elides_mask(&self, e: &Expr, ctx: MaskContext) -> bool {
        match self.raw_bound(e) {
            Some((raw, bits)) => may_skip_mask(raw, bits, ctx, self.limit),
            None => false,
        }
    }

    /// The unmasked form of an integer equality between a mask site `e` and the constant `c`.
    /// `c` is given in its stored masked form.
    ///
    /// `wrap(v) == c` holds exactly when raw `v` lands on `c + k * 2^bits`.
    /// Suppose the raw interval of `v` meets exactly one such candidate.
    /// Then the mask drops, and `v` compares against that candidate directly.
    ///
    /// The constant then migrates across the raw add/sub-by-constant layers the rendering exposes.
    /// For example, `x - c1 == c'` is `x == c' + c1`.
    /// It stops at the first layer whose own mask stays.
    /// The result has three parts:
    ///
    /// - the expression to render;
    /// - the context to render it in;
    /// - the exact comparison constant.
    ///
    /// `None` keeps the mask in three cases:
    ///
    /// - `e` carries none;
    /// - several candidates fit the interval;
    /// - no candidate fits.
    ///   The comparison is then statically false.
    ///   But the operand can hold a trapping load or division, so it must still run.
    ///
    /// The intervals, the elision checks, and the emission must agree on which masks drop.
    /// So a backend with a per-function analysis must route two things through one `Elision`.
    /// Those are this rewrite and its rendering.
    pub fn eq_const_rewrite<'a>(
        &self,
        e: &'a Expr,
        c: u64,
    ) -> Option<(&'a Expr, MaskContext, i128)> {
        let (raw, bits) = self.raw_bound(e)?;
        // An interval touching `CEILING` may have been clamped.
        // The clamp may hide candidates beyond `CEILING`.
        if raw.lo <= -CEILING || raw.hi >= CEILING {
            return None;
        }
        let module = 1i128 << bits;
        let c = i128::from(c);
        let k_min = (raw.lo - c + module - 1).div_euclid(module);
        let k_max = (raw.hi - c).div_euclid(module);
        if k_min != k_max {
            return None;
        }
        let mut e = e;
        let mut target = c + k_min * module;
        let mut ctx = MaskContext::Reducing;
        // Invariant: `e` rendered in `ctx` is the raw arithmetic form the algebra below rewrites.
        // At the top, the rewrite itself replaces the mask.
        // Deeper, elision is checked before descending.
        loop {
            use BinOp::*;
            let peeled = match e {
                Expr::Un(UnOp::I32WrapI64, x) => Some((&**x, target)),
                Expr::Bin(I32Add | I64Add, x, y) => match (int_const(x), int_const(y)) {
                    (Some(c1), None) => Some((&**y, target - i128::from(c1))),
                    (None, Some(c1)) => Some((&**x, target - i128::from(c1))),
                    _ => None,
                },
                Expr::Bin(I32Sub | I64Sub, x, y) => match (int_const(x), int_const(y)) {
                    // `c1 - v == t` gives `v == c1 - t`.
                    (Some(c1), None) => Some((&**y, i128::from(c1) - target)),
                    (None, Some(c1)) => Some((&**x, target + i128::from(c1))),
                    _ => None,
                },
                _ => None,
            };
            let Some((inner, t)) = peeled else { break };
            e = inner;
            target = t;
            ctx = MaskContext::Modular;
            if !self.elides_mask(e, MaskContext::Modular) {
                break;
            }
        }
        Some((e, ctx, target))
    }

    fn member(&self, var: Var) -> bool {
        match var {
            Var::Local(i) => self.locals.contains_key(&i),
            Var::Temp(t) => self.temps.contains_key(&t),
        }
    }

    /// Join a definition's bound into `var`'s interval, reporting whether it changed.
    /// From pass [`WIDEN_AFTER`] on, a still-changing interval is widened.
    /// It widens to its masked width first and past the limit after that.
    /// Growth too slow to wait out then ends in a bounded number of steps.
    /// An example of such growth is a loop counter gaining 1 per pass.
    /// A bitwise `&` is a definition whose bound is narrow on its own.
    /// Such a definition still settles at the masked width instead of returning to must-mask.
    fn join(&mut self, var: Var, b: Bound, bits: u32, pass: usize) -> bool {
        let cur = match var {
            Var::Local(i) => self.locals.get_mut(&i),
            Var::Temp(t) => self.temps.get_mut(&t),
        };
        let Some(cur) = cur else { return false };
        let mut next = cur.union(b);
        if next == *cur {
            return false;
        }
        if pass >= WIDEN_AFTER {
            next = if cur.lo <= 0 && cur.hi >= (1i128 << bits) - 1 {
                Bound::new(-CEILING, CEILING)
            } else {
                next.union(Bound::masked(bits))
            };
        }
        *cur = next;
        true
    }

    /// The interval of the value `e`'s rendering takes when consumed in `ctx`.
    /// It follows the elision policy of [`Elision::elides_mask`].
    /// `bits` is the width of `e`'s integer type.
    /// The caller knows it from the operation consuming `e`.
    fn bound(&self, e: &Expr, bits: u32, ctx: MaskContext) -> Bound {
        if let Some((raw, _)) = self.raw_bound(e) {
            return if may_skip_mask(raw, bits, ctx, self.limit) {
                raw
            } else {
                // The kept mask reduces modulo 2^bits.
                Bound::masked(bits)
            };
        }
        use MaskContext::Masked;
        match e {
            Expr::I32Const(v) => Bound::exact(i128::from(*v)),
            Expr::I64Const(v) => Bound::exact(i128::from(*v)),
            Expr::LocalGet(i) => self
                .locals
                .get(i)
                .copied()
                .unwrap_or_else(|| Bound::masked(bits)),
            Expr::Temp(t) => self
                .temps
                .get(t)
                .copied()
                .unwrap_or_else(|| Bound::masked(bits)),
            Expr::GlobalGet(_) => Bound::masked(bits),
            // wasm's memory is capped at 65536 pages.
            Expr::MemorySize => Bound::new(0, 1 << 16),
            Expr::Load { op, .. } => load_bound(*op, bits),
            Expr::Select { then, els, .. } => self
                .bound(then, bits, Masked)
                .union(self.bound(els, bits, Masked)),
            Expr::Un(op, a) => match op {
                UnOp::I32Eqz | UnOp::I64Eqz => Bound::new(0, 1),
                UnOp::I32Clz | UnOp::I32Ctz | UnOp::I32Popcnt => Bound::new(0, 32),
                UnOp::I64Clz | UnOp::I64Ctz | UnOp::I64Popcnt => Bound::new(0, 64),
                UnOp::I64ExtendI32U => self.bound(a, 32, Masked),
                _ => Bound::masked(bits),
            },
            Expr::Bin(op, a, b) => {
                use BinOp::*;
                if crate::comparison(*op).is_some() {
                    return Bound::new(0, 1);
                }
                match op {
                    I32And | I64And | I32Or | I64Or | I32Xor | I64Xor => {
                        self.word_result(bitwise_bound(
                            matches!(op, I32And | I64And),
                            self.bound(a, bits, self.operand_context(*op, 0, b, ctx)),
                            self.bound(b, bits, self.operand_context(*op, 1, a, ctx)),
                        ))
                    }
                    I32ShrU | I64ShrU => {
                        let ba = self.bound(a, bits, Masked);
                        let (cmin, cmax) = count_bound(b, bits);
                        Bound::new(
                            (ba.lo >> cmin).min(ba.lo >> cmax),
                            (ba.hi >> cmin).max(ba.hi >> cmax),
                        )
                    }
                    _ => Bound::masked(bits),
                }
            }
            Expr::F32Const(_) | Expr::F64Const(_) => Bound::masked(bits),
        }
    }

    /// The interval of a bitwise operator's or `<<`'s result, from its two's-complement interval.
    /// Under [`IntModel::Perl`], a result outside `[0, 2^64)` comes out as a different word.
    fn word_result(&self, b: Bound) -> Bound {
        let word = Bound::masked(64);
        if self.model == IntModel::Perl && !(b.lo >= word.lo && b.hi <= word.hi) {
            word
        } else {
            b
        }
    }

    /// The interval of `e`'s value rendered without its own result mask, and that mask's width.
    /// It is `None` when `e` carries no mask of its own.
    fn raw_bound(&self, e: &Expr) -> Option<(Bound, u32)> {
        use BinOp::*;
        use MaskContext::Modular;
        match e {
            Expr::Un(UnOp::I32WrapI64, a) => Some((self.bound(a, 64, Modular), 32)),
            Expr::Bin(I32Mul | I64Add | I64Sub | I64Mul | I32ShrS | I64ShrS, ..)
                if self.model == IntModel::Perl =>
            {
                None
            }
            Expr::Bin(op, a, b) => {
                let bits = match op {
                    I32Add | I32Sub | I32Mul | I32Shl | I32ShrS => 32,
                    I64Add | I64Sub | I64Mul | I64Shl | I64ShrS => 64,
                    _ => return None,
                };
                let ba = self.bound(a, bits, self.operand_context(*op, 0, b, Modular));
                let bb = |b: &Expr| self.bound(b, bits, Modular);
                let raw = match op {
                    I32Add | I64Add => {
                        let bb = bb(b);
                        Bound::new(ba.lo.saturating_add(bb.lo), ba.hi.saturating_add(bb.hi))
                    }
                    I32Sub | I64Sub => {
                        let bb = bb(b);
                        Bound::new(ba.lo.saturating_sub(bb.hi), ba.hi.saturating_sub(bb.lo))
                    }
                    I32Mul | I64Mul => {
                        let bb = bb(b);
                        let c = [
                            ba.lo.saturating_mul(bb.lo),
                            ba.lo.saturating_mul(bb.hi),
                            ba.hi.saturating_mul(bb.lo),
                            ba.hi.saturating_mul(bb.hi),
                        ];
                        Bound::new(*c.iter().min().unwrap(), *c.iter().max().unwrap())
                    }
                    I32Shl | I64Shl => {
                        let (cmin, cmax) = count_bound(b, bits);
                        let shl = |v: i128, c: u32| v.saturating_mul(1i128 << c);
                        let c = [
                            shl(ba.lo, cmin),
                            shl(ba.lo, cmax),
                            shl(ba.hi, cmin),
                            shl(ba.hi, cmax),
                        ];
                        let raw = Bound::new(*c.iter().min().unwrap(), *c.iter().max().unwrap());
                        // A count that folds to 0 emits the operand alone, with no `<<`.
                        if self.shift_count_mode(b, bits) == ShiftCountMode::Identity {
                            raw
                        } else {
                            self.word_result(raw)
                        }
                    }
                    // The backend emits the `Masked` operand itself, with no signed view.
                    I32ShrS | I64ShrS
                        if self.shift_count_mode(b, bits) == ShiftCountMode::Identity =>
                    {
                        ba
                    }
                    I32ShrS | I64ShrS => {
                        let s = signed_view(ba, bits);
                        let (cmin, cmax) = count_bound(b, bits);
                        let c = [s.lo >> cmin, s.lo >> cmax, s.hi >> cmin, s.hi >> cmax];
                        Bound::new(*c.iter().min().unwrap(), *c.iter().max().unwrap())
                    }
                    _ => unreachable!("filtered by the bits match above"),
                };
                Some((raw, bits))
            }
            _ => None,
        }
    }
}

/// [`Elision::eq_const_rewrite`] with no variables tracked.
pub fn eq_const_rewrite(e: &Expr, c: u64, limit: i128) -> Option<(&Expr, MaskContext, i128)> {
    Elision::none(limit).eq_const_rewrite(e, c)
}

/// The value of an integer constant, in its stored masked-unsigned form.
fn int_const(e: &Expr) -> Option<u64> {
    match e {
        Expr::I32Const(v) => Some(u64::from(*v)),
        Expr::I64Const(v) => Some(*v),
        _ => None,
    }
}

/// The conversion-time fold of a constant AND chain.
/// In `x & c1 & c2`, the two constants meet in one `c1 & c2` by associativity.
/// `a` and `b` are the operands of the outermost AND; `Some` only when at least two constants fold.
/// The residual expression is consumed in [`MaskContext::Reducing`].
/// The non-constant operand of any AND with a constant is consumed the same way.
pub fn fold_and_chain<'a>(a: &'a Expr, b: &'a Expr) -> Option<(&'a Expr, u64)> {
    let (mut e, mut c) = and_const_split(a, b)?;
    let mut folded = false;
    while let Expr::Bin(BinOp::I32And | BinOp::I64And, x, y) = e {
        match and_const_split(x, y) {
            Some((inner, c2)) => {
                e = inner;
                c &= c2;
                folded = true;
            }
            None => break,
        }
    }
    folded.then_some((e, c))
}

/// The non-constant operand of an AND, and the constant operand beside it.
/// It is `Some` only when exactly one operand is an integer constant.
fn and_const_split<'a>(a: &'a Expr, b: &'a Expr) -> Option<(&'a Expr, u64)> {
    match (int_const(a), int_const(b)) {
        (Some(c), None) => Some((b, c)),
        (None, Some(c)) => Some((a, c)),
        _ => None,
    }
}

/// The integer width the masking convention covers.
/// Floats and references are never mask candidates.
fn int_bits(ty: ValType) -> Option<u32> {
    match ty {
        ValType::I32 => Some(32),
        ValType::I64 => Some(64),
        _ => None,
    }
}

/// A store's destination: the two variable kinds the dataflow tracks.
#[derive(Clone, Copy)]
enum Var {
    Local(u32),
    Temp(Temp),
}

/// One dataflow-relevant position directly in a statement.
enum Site<'a> {
    /// `var = expr` (`Stmt::LocalSet` / `Stmt::Assign`).
    /// It is rendered in modular context when `var` stores unmasked.
    Assign(Var, &'a Expr),
    /// `dst = src`, a branch-result copy between temps (`BrTarget::Label`'s `assigns`).
    Copy(Temp, Temp),
    /// `temp` receives an externally produced value of full masked width.
    /// Examples are a call result, `memory.grow`, and an exception payload.
    External(Temp),
    /// `expr` is a statement root whose exact value is observed.
    /// Reads inside it follow the consumption table from `Masked` down.
    Observe(&'a Expr),
    /// `expr` is a statement root a memory unit consumes.
    /// It is a store's address or value, or a `memory.copy` or `memory.fill` operand.
    /// The unit reduces its operand itself.
    /// So reads inside it follow the consumption table from `Modular` down.
    ModularRoot(&'a Expr),
}

/// Every dataflow-relevant position directly in `stmt`.
/// Nested statement sequences are reached by [`Stmt::any`].
/// A condition is an observation root.
/// Boolean lowering tests the exact value (comparison operands, zero tests).
/// The table takes over below it.
fn sites<'a>(stmt: &'a Stmt, f: &mut impl FnMut(Site<'a>)) {
    fn target<'a>(t: &'a BrTarget, f: &mut dyn FnMut(Site<'a>)) {
        match t {
            BrTarget::Return { values } => {
                for v in values {
                    f(Site::Observe(v));
                }
            }
            BrTarget::Label { assigns, .. } => {
                for (dst, src) in assigns {
                    f(Site::Copy(*dst, *src));
                }
            }
        }
    }
    match stmt {
        Stmt::Assign { dst, expr } => f(Site::Assign(Var::Temp(*dst), expr)),
        Stmt::LocalSet { idx, expr } => f(Site::Assign(Var::Local(*idx), expr)),
        Stmt::GlobalSet { expr, .. } => f(Site::Observe(expr)),
        Stmt::Store { addr, value, .. } => {
            f(Site::ModularRoot(addr));
            f(Site::ModularRoot(value));
        }
        Stmt::If { cond, .. } => f(Site::Observe(cond)),
        Stmt::Br(t) => target(t, f),
        Stmt::BrIf { cond, target: t } => {
            f(Site::Observe(cond));
            target(t, f);
        }
        Stmt::BrTable {
            index,
            targets,
            default,
        } => {
            f(Site::Observe(index));
            for t in targets {
                target(t, f);
            }
            target(default, f);
        }
        Stmt::Return { values } => {
            for v in values {
                f(Site::Observe(v));
            }
        }
        Stmt::Call { args, results, .. } => {
            for a in args {
                f(Site::Observe(a));
            }
            for r in results {
                f(Site::External(*r));
            }
        }
        Stmt::CallIndirect {
            index,
            args,
            results,
            ..
        } => {
            f(Site::Observe(index));
            for a in args {
                f(Site::Observe(a));
            }
            for r in results {
                f(Site::External(*r));
            }
        }
        Stmt::ReturnCall { args, .. } => {
            for a in args {
                f(Site::Observe(a));
            }
        }
        Stmt::ReturnCallIndirect { index, args, .. } => {
            f(Site::Observe(index));
            for a in args {
                f(Site::Observe(a));
            }
        }
        Stmt::MemoryGrow { dst, delta } => {
            f(Site::Observe(delta));
            f(Site::External(*dst));
        }
        Stmt::MemoryCopy { dst, src, len } => {
            f(Site::ModularRoot(dst));
            f(Site::ModularRoot(src));
            f(Site::ModularRoot(len));
        }
        Stmt::MemoryFill { dst, val, len } => {
            f(Site::ModularRoot(dst));
            f(Site::ModularRoot(val));
            f(Site::ModularRoot(len));
        }
        Stmt::MemoryInit { dst, src, len, .. }
        | Stmt::TableInit { dst, src, len, .. }
        | Stmt::TableCopy { dst, src, len, .. } => {
            f(Site::Observe(dst));
            f(Site::Observe(src));
            f(Site::Observe(len));
        }
        Stmt::TryTable { catches, .. } => {
            for c in catches {
                for t in &c.value_temps {
                    f(Site::External(*t));
                }
                target(&c.target, f);
            }
        }
        Stmt::Throw { args, .. } => {
            for a in args {
                f(Site::Observe(a));
            }
        }
        Stmt::ThrowRef { exn } => f(Site::Observe(exn)),
        Stmt::SourceLine(_)
        | Stmt::Block { .. }
        | Stmt::Loop { .. }
        | Stmt::DataDrop { .. }
        | Stmt::ElemDrop { .. }
        | Stmt::Unreachable => {}
    }
}

/// The reads of locals and temps inside `e` that observe the exact value.
/// It mirrors the contexts emission threads through the tree:
///
/// - operands per the consumption table;
/// - a load address handed modular to its memory unit;
/// - `Select`'s condition and arms.
///
/// A read under a `Reducing` consumer observes only bits congruence preserves.
/// That is the table's constant-AND rule.
/// So, like a `Modular` read, it does not count.
fn scan_reads(e: &Expr, ctx: MaskContext, on_masked_read: &mut impl FnMut(&Expr)) {
    match e {
        Expr::LocalGet(_) | Expr::Temp(_) => {
            if ctx == MaskContext::Masked {
                on_masked_read(e);
            }
        }
        Expr::Un(op, a) => scan_reads(a, un_operand_context(*op), on_masked_read),
        Expr::Bin(op, a, b) => {
            scan_reads(a, bin_operand_context(*op, 0, b, ctx), on_masked_read);
            scan_reads(b, bin_operand_context(*op, 1, a, ctx), on_masked_read);
        }
        Expr::Load { addr, .. } => scan_reads(addr, MaskContext::Modular, on_masked_read),
        Expr::Select { cond, then, els } => {
            scan_reads(cond, MaskContext::Masked, on_masked_read);
            scan_reads(then, MaskContext::Masked, on_masked_read);
            scan_reads(els, MaskContext::Masked, on_masked_read);
        }
        Expr::I32Const(_)
        | Expr::I64Const(_)
        | Expr::F32Const(_)
        | Expr::F64Const(_)
        | Expr::GlobalGet(_)
        | Expr::MemorySize => {}
    }
}

fn remove_read(el: &mut Elision, read: &Expr) -> bool {
    match read {
        Expr::LocalGet(i) => el.locals.remove(i).is_some(),
        Expr::Temp(t) => el.temps.remove(t).is_some(),
        _ => false,
    }
}

/// The qualification half: remove every variable one of whose reads observes the exact value.
/// It starts from everything tracked and only removes.
/// A store root or a copy counts as modular exactly while its destination is still tracked.
/// So one removal can cause more.
/// Each changing pass removes at least one variable, which bounds the passes.
/// The surviving set is consistent as a whole.
/// Copy cycles among the remaining variables are sound because none is ever observed exactly.
fn qualify(el: &mut Elision, func: &Func) {
    loop {
        let mut changed = false;
        Stmt::any(&func.body, &mut |stmt| {
            sites(stmt, &mut |site| match site {
                Site::Assign(var, e) => {
                    let ctx = if el.member(var) {
                        MaskContext::Modular
                    } else {
                        MaskContext::Masked
                    };
                    scan_reads(e, ctx, &mut |read| changed |= remove_read(el, read));
                }
                Site::Copy(dst, src) => {
                    if !el.member(Var::Temp(dst)) {
                        changed |= el.temps.remove(&src).is_some();
                    }
                }
                Site::External(_) => {}
                Site::Observe(e) => {
                    scan_reads(e, MaskContext::Masked, &mut |read| {
                        changed |= remove_read(el, read)
                    });
                }
                Site::ModularRoot(e) => {
                    scan_reads(e, MaskContext::Modular, &mut |read| {
                        changed |= remove_read(el, read)
                    });
                }
            });
            false
        });
        if !changed {
            break;
        }
    }
}

/// Kleene passes before [`Elision::join`] starts widening.
/// They are enough for chains of narrow definitions to settle without it.
const WIDEN_AFTER: usize = 3;

/// The interval half: Kleene iteration from the seeds.
/// The seeds are these:
///
/// - a parameter at full masked width;
/// - a declared local at its zero initializer;
/// - a temp at zero.
///
/// The iteration joins every definition's bound until a pass changes nothing.
/// Joins only grow, and widening caps how often each variable can change.
/// So the iteration ends.
/// The unchanged pass confirms that every tracked interval contains all its definitions' bounds.
/// That is what makes the recorded intervals hold at runtime.
/// Variables whose interval went past the limit then return to must-mask.
/// The count of `demoted` variables is returned.
fn solve(el: &mut Elision, params: &[ValType], func: &Func) -> usize {
    for (i, b) in el.locals.iter_mut() {
        let i = *i as usize;
        *b = if i < params.len() {
            Bound::masked(int_bits(params[i]).expect("tracked locals are integers"))
        } else {
            Bound::exact(0)
        };
    }
    for b in el.temps.values_mut() {
        *b = Bound::exact(0);
    }
    let mut pass = 0;
    loop {
        let mut changed = false;
        Stmt::any(&func.body, &mut |stmt| {
            sites(stmt, &mut |site| match site {
                Site::Assign(var, e) => {
                    if el.member(var) {
                        let bits = var_bits(var, params, func).expect("tracked vars are integers");
                        let b = el.bound(e, bits, MaskContext::Modular);
                        changed |= el.join(var, b, bits, pass);
                    }
                }
                Site::Copy(dst, src) => {
                    if let Some(bits) = int_bits(src.ty) {
                        let b = el
                            .temps
                            .get(&src)
                            .copied()
                            .unwrap_or_else(|| Bound::masked(bits));
                        changed |= el.join(Var::Temp(dst), b, bits, pass);
                    }
                }
                Site::External(t) => {
                    if let Some(bits) = int_bits(t.ty) {
                        changed |= el.join(Var::Temp(t), Bound::masked(bits), bits, pass);
                    }
                }
                Site::Observe(_) | Site::ModularRoot(_) => {}
            });
            false
        });
        if !changed {
            break;
        }
        pass += 1;
    }
    let limit = el.limit;
    let mut demoted = 0;
    let mut keep = |b: &Bound| {
        let keep = b.within(limit);
        if !keep {
            demoted += 1;
        }
        keep
    };
    el.locals.retain(|_, b| keep(b));
    el.temps.retain(|_, b| keep(b));
    demoted
}

fn var_bits(var: Var, params: &[ValType], func: &Func) -> Option<u32> {
    match var {
        Var::Local(i) => {
            let i = i as usize;
            let ty = if i < params.len() {
                params[i]
            } else {
                func.locals[i - params.len()]
            };
            int_bits(ty)
        }
        Var::Temp(t) => int_bits(t.ty),
    }
}

/// The values a shift count takes after its semantic `& (bits - 1)`.
/// They are exact for a constant, and the full `0..bits` otherwise.
fn count_bound(b: &Expr, bits: u32) -> (u32, u32) {
    match b {
        Expr::I32Const(v) => {
            let c = v & (bits - 1);
            (c, c)
        }
        Expr::I64Const(v) => {
            let c = (*v & u64::from(bits - 1)) as u32;
            (c, c)
        }
        _ => (0, bits - 1),
    }
}

/// The interval of the signed view (`s32`/`s64`) of a masked interval.
/// It is the identity below the sign bit, and the full signed range once the interval reaches it.
fn signed_view(a: Bound, bits: u32) -> Bound {
    let half = 1i128 << (bits - 1);
    if a.lo >= 0 && a.hi < half {
        a
    } else {
        Bound::new(-half, half - 1)
    }
}

/// Bitwise `&`, `|`, `^` on two's-complement integers.
/// `x & y` with a non-negative `y` never sets a bit `y` lacks, whatever `x`'s sign.
/// So `0 <= x & y <= y`.
/// `|` and `^` of non-negative operands stay inside the operands' bit envelope.
/// Otherwise, anything representable in the covering two's-complement width can come out.
fn bitwise_bound(is_and: bool, a: Bound, b: Bound) -> Bound {
    if is_and {
        match (a.lo >= 0, b.lo >= 0) {
            (true, true) => return Bound::new(0, a.hi.min(b.hi)),
            (true, false) => return Bound::new(0, a.hi),
            (false, true) => return Bound::new(0, b.hi),
            (false, false) => {}
        }
    } else if a.lo >= 0 && b.lo >= 0 {
        let h = a.hi.max(b.hi);
        let bits = 128 - (h as u128).leading_zeros();
        return if bits >= 100 {
            Bound::new(0, CEILING)
        } else {
            Bound::new(0, (1i128 << bits) - 1)
        };
    }
    let mut p = 1i128;
    while p < CEILING && (a.lo < -p || a.hi >= p || b.lo < -p || b.hi >= p) {
        p <<= 1;
    }
    Bound::new(-p, p - 1)
}

/// The masked range a load produces, exact for the zero-extending narrow loads.
/// A sign-extending load is stored re-masked, so it spans the full destination width.
fn load_bound(op: LoadOp, bits: u32) -> Bound {
    use LoadOp::*;
    match op {
        I32Load8U | I64Load8U => Bound::new(0, 0xff),
        I32Load16U | I64Load16U => Bound::new(0, 0xffff),
        I64Load32U => Bound::new(0, 0xffff_ffff),
        I32Load => Bound::masked(32),
        I64Load => Bound::masked(64),
        _ => Bound::masked(bits),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use MaskContext::{Masked, Modular, Reducing};

    const LIMIT: i128 = 1 << 62;

    fn local(idx: u32) -> Expr {
        Expr::LocalGet(idx)
    }

    fn bin(op: BinOp, a: Expr, b: Expr) -> Expr {
        Expr::Bin(op, Box::new(a), Box::new(b))
    }

    fn load8u() -> Expr {
        Expr::Load {
            op: LoadOp::I64Load8U,
            addr: Box::new(local(0)),
            offset: 0,
        }
    }

    fn elides_modular(e: &Expr) -> bool {
        elides_mask(e, Modular, LIMIT)
    }

    #[test]
    fn i32_add_and_sub_of_full_range_operands_elide() {
        assert!(elides_modular(&bin(BinOp::I32Add, local(0), local(1))));
        assert!(elides_modular(&bin(BinOp::I32Sub, local(0), local(1))));
    }

    #[test]
    fn i32_mul_of_full_range_operands_keeps_its_mask() {
        // (2^32 - 1)^2 exceeds the Fixnum limit.
        assert!(!elides_modular(&bin(BinOp::I32Mul, local(0), local(1))));
    }

    #[test]
    fn i32_mul_of_narrowed_operands_elides() {
        let byte = |idx| bin(BinOp::I32And, local(idx), Expr::I32Const(0xff));
        assert!(elides_modular(&bin(BinOp::I32Mul, byte(0), byte(1))));
    }

    #[test]
    fn and_bounds_by_a_non_negative_operand_alone() {
        // The unmasked difference can be negative, but `& 0xff` still lands in 0..255.
        // So the product elides.
        let byte_of_diff = |i, j| {
            bin(
                BinOp::I32And,
                bin(BinOp::I32Sub, local(i), local(j)),
                Expr::I32Const(0xff),
            )
        };
        assert!(elides_modular(&bin(
            BinOp::I32Mul,
            byte_of_diff(0, 1),
            byte_of_diff(2, 3)
        )));
    }

    #[test]
    fn i32_shr_s_always_elides() {
        // The raw signed value is within [-2^31, 2^31), well inside the limit.
        assert!(elides_modular(&bin(BinOp::I32ShrS, local(0), local(1))));
    }

    #[test]
    fn shl_elides_only_under_a_small_count_or_operand() {
        // Full range shifted by an unknown count reaches 2^63.
        assert!(!elides_modular(&bin(BinOp::I32Shl, local(0), local(1))));
        // An exact small count keeps the raw value within the limit.
        assert!(elides_modular(&bin(
            BinOp::I32Shl,
            local(0),
            Expr::I32Const(4)
        )));
    }

    #[test]
    fn wrap_elides_only_for_a_narrow_i64() {
        let wrap = |e: Expr| Expr::Un(UnOp::I32WrapI64, Box::new(e));
        // A full-range i64 exceeds the limit, so the wrap's mask stays.
        assert!(!elides_modular(&wrap(local(0))));
        assert!(elides_modular(&wrap(load8u())));
        // The high half extracted by `>> 32` is bounded by 2^32.
        assert!(elides_modular(&wrap(bin(
            BinOp::I64ShrU,
            local(0),
            Expr::I64Const(32)
        ))));
    }

    #[test]
    fn i64_arithmetic_elides_only_with_provably_narrow_operands() {
        assert!(!elides_modular(&bin(BinOp::I64Add, local(0), local(1))));
        assert!(!elides_modular(&bin(BinOp::I64ShrS, local(0), local(1))));
        assert!(elides_modular(&bin(
            BinOp::I64Add,
            load8u(),
            Expr::I64Const(1)
        )));
    }

    #[test]
    fn nested_elision_bounds_compose() {
        // (l0 + l1) + l2 unmasked is below 3 * 2^32.
        let inner = bin(BinOp::I32Add, local(0), local(1));
        assert!(elides_modular(&bin(BinOp::I32Add, inner, local(2))));
        // ((l0 + l1) * l2) unmasked reaches 2^65.
        // So the `mul` keeps its mask even though its operand elides.
        let inner = bin(BinOp::I32Add, local(0), local(1));
        assert!(!elides_modular(&bin(BinOp::I32Mul, inner, local(2))));
    }

    #[test]
    fn shift_count_folds_a_constant_reduced_modulo_the_width() {
        use ShiftCountMode::{Constant, Identity};
        assert_eq!(shift_count_mode(&Expr::I32Const(2), 32, LIMIT), Constant(2));
        // A count that reduces to 0 leaves no shift.
        assert_eq!(shift_count_mode(&Expr::I32Const(0), 32, LIMIT), Identity);
        assert_eq!(shift_count_mode(&Expr::I32Const(32), 32, LIMIT), Identity);
        assert_eq!(shift_count_mode(&Expr::I64Const(64), 64, LIMIT), Identity);
        // 32 and 63 are valid i64 counts and stay themselves.
        assert_eq!(
            shift_count_mode(&Expr::I64Const(32), 64, LIMIT),
            Constant(32)
        );
        assert_eq!(
            shift_count_mode(&Expr::I64Const(63), 64, LIMIT),
            Constant(63)
        );
        // A wrapped negative reduces like any other bit pattern.
        assert_eq!(
            shift_count_mode(&Expr::I32Const(-3i32 as u32), 32, LIMIT),
            Constant(29)
        );
    }

    #[test]
    fn signed_shift_by_zero_is_bound_as_its_masked_operand() {
        // The signed view of a full-range operand reaches negative values.
        // A count that reduces to 0 emits the operand with no signed view, so no mask is needed.
        let shr = bin(BinOp::I32ShrS, local(0), Expr::I32Const(32));
        assert!(elides_mask(&shr, Masked, LIMIT));
        // An equality against the top value finds that value, not its signed view -1.
        let (e, _, t) = eq_const_rewrite(&shr, 0xffff_ffff, LIMIT)
            .expect("one raw value masks to the constant");
        assert!(matches!(e, Expr::Bin(BinOp::I32ShrS, ..)));
        assert_eq!(t, 0xffff_ffff);
        // A count that reduces to 1 keeps the signed view.
        let shr = bin(BinOp::I32ShrS, local(0), Expr::I32Const(33));
        assert!(!elides_mask(&shr, Masked, LIMIT));
    }

    #[test]
    fn shift_count_drops_the_reduction_only_for_a_provably_in_range_count() {
        use ShiftCountMode::{InRange, Masked};
        // The doubled reduction wasm code produces: the count `l0 & 63` already sits in 0..64.
        assert_eq!(
            shift_count_mode(&bin(BinOp::I64And, local(0), Expr::I64Const(63)), 64, LIMIT),
            InRange
        );
        // A full-range count keeps the reduction.
        assert_eq!(shift_count_mode(&local(0), 64, LIMIT), Masked);
        // `clz` reaches the width itself (32 on an i32 zero), one past the last valid count.
        assert_eq!(
            shift_count_mode(&Expr::Un(UnOp::I32Clz, Box::new(local(0))), 32, LIMIT),
            Masked
        );
        // A sub elides its mask under a modular consumer, but its exact rendering can be negative.
        // The in-range proof binds the Masked rendering, so the reduction stays.
        assert_eq!(
            shift_count_mode(&bin(BinOp::I32Sub, local(0), local(1)), 32, LIMIT),
            Masked
        );
    }

    #[test]
    fn operand_contexts_follow_the_table() {
        let l = local(1);
        assert_eq!(bin_operand_context(BinOp::I32Add, 0, &l, Masked), Modular);
        assert_eq!(bin_operand_context(BinOp::I32ShrU, 0, &l, Modular), Masked);
        assert_eq!(bin_operand_context(BinOp::I32ShrU, 1, &l, Masked), Modular);
        assert_eq!(bin_operand_context(BinOp::I32And, 0, &l, Modular), Modular);
        assert_eq!(bin_operand_context(BinOp::I32And, 0, &l, Masked), Masked);
        assert_eq!(bin_operand_context(BinOp::I32DivU, 0, &l, Modular), Masked);
        assert_eq!(un_operand_context(UnOp::I32WrapI64), Modular);
        assert_eq!(un_operand_context(UnOp::I64ExtendI32U), Masked);
    }

    #[test]
    fn a_constant_and_sibling_makes_the_operand_context_reducing() {
        let c = Expr::I32Const(0xff);
        let c64 = Expr::I64Const(0xff);
        let l = local(1);
        assert_eq!(bin_operand_context(BinOp::I32And, 0, &c, Masked), Reducing);
        assert_eq!(
            bin_operand_context(BinOp::I64And, 0, &c64, Masked),
            Reducing
        );
        // Only AND reduces its other operand; OR and XOR pass the high bits through.
        assert_eq!(bin_operand_context(BinOp::I32Or, 0, &c, Masked), Masked);
        assert_eq!(bin_operand_context(BinOp::I32Xor, 0, &c, Masked), Masked);
        // A reducing consumer weakens to modular through a bitwise operator without a mask.
        assert_eq!(bin_operand_context(BinOp::I32Xor, 0, &l, Reducing), Modular);
        assert_eq!(bin_operand_context(BinOp::I32And, 0, &l, Reducing), Modular);
    }

    #[test]
    fn a_reducing_consumer_drops_the_mask_with_no_bound_guard() {
        // A full-range product exceeds the limit, so a modular consumer keeps its mask.
        // A reducing consumer drops it.
        let mul = bin(BinOp::I32Mul, local(0), local(1));
        assert!(!elides_mask(&mul, Modular, LIMIT));
        assert!(elides_mask(&mul, Reducing, LIMIT));
        let wrap = Expr::Un(UnOp::I32WrapI64, Box::new(local(0)));
        assert!(!elides_mask(&wrap, Modular, LIMIT));
        assert!(elides_mask(&wrap, Reducing, LIMIT));
        // A site without a mask has nothing to drop in any context.
        assert!(!elides_mask(&local(0), Reducing, LIMIT));
    }

    #[test]
    fn an_identity_mask_drops_in_every_context() {
        // The high half extracted by `>> 32` sits in [0, 2^32).
        // So the wrap is the identity even at an observation point.
        let wrap = Expr::Un(
            UnOp::I32WrapI64,
            Box::new(bin(BinOp::I64ShrU, local(0), Expr::I64Const(32))),
        );
        assert!(elides_mask(&wrap, Masked, LIMIT));
        // A raw interval reaching outside [0, 2^32) is not the identity.
        // So the mask stays under a masked consumer.
        let add = bin(BinOp::I32Add, local(0), local(1));
        assert!(!elides_mask(&add, Masked, LIMIT));
        let sub = bin(BinOp::I32Sub, local(0), Expr::I32Const(1));
        assert!(!elides_mask(&sub, Masked, LIMIT));
        // A sum of narrowed operands stays inside the width: identity again.
        let narrow_add = bin(BinOp::I32Add, load8u(), Expr::I32Const(1));
        assert!(elides_mask(&narrow_add, Masked, LIMIT));
    }

    #[test]
    fn and_chains_fold_their_constants() {
        let chain = bin(
            BinOp::I32And,
            bin(BinOp::I32And, local(0), Expr::I32Const(0xff00)),
            Expr::I32Const(0x0ff0),
        );
        let Expr::Bin(_, a, b) = &chain else {
            unreachable!()
        };
        let (e, c) = fold_and_chain(a, b).expect("two constants fold");
        assert!(matches!(e, Expr::LocalGet(0)));
        assert_eq!(c, 0x0f00);
        // Constants on either side of either AND fold the same.
        let chain = bin(
            BinOp::I64And,
            Expr::I64Const(0xff),
            bin(BinOp::I64And, Expr::I64Const(0x0f), local(0)),
        );
        let Expr::Bin(_, a, b) = &chain else {
            unreachable!()
        };
        let (e, c) = fold_and_chain(a, b).expect("two constants fold");
        assert!(matches!(e, Expr::LocalGet(0)));
        assert_eq!(c, 0x0f);
    }

    #[test]
    fn and_chain_folding_needs_two_constants() {
        // A single constant is the plain AND shape, not a chain.
        assert!(fold_and_chain(&local(0), &Expr::I32Const(0xff)).is_none());
        // No constant at the outer AND leaves nothing to fold into.
        let inner = bin(BinOp::I32And, local(0), Expr::I32Const(0xff));
        assert!(fold_and_chain(&inner, &local(1)).is_none());
    }

    #[test]
    fn eq_rewrite_finds_the_one_matching_value_and_migrates_the_constant() {
        // `(l0 - 5) & 0xffffffff == 7` has raw interval [-5, 2^32 - 6], and only 7 fits.
        // The constant migrates to `l0 == 12`.
        let sub = bin(BinOp::I32Sub, local(0), Expr::I32Const(5));
        let (e, ctx, t) =
            eq_const_rewrite(&sub, 7, LIMIT).expect("one raw value masks to the constant");
        assert!(matches!(e, Expr::LocalGet(0)));
        assert_eq!(ctx, Modular);
        assert_eq!(t, 12);
        // `5 - l0` flips the migration: `l0 == 5 - 7` lands on the wrapped candidate 7 - 2^32.
        let rsub = bin(BinOp::I32Sub, Expr::I32Const(5), local(0));
        let (e, _, t) =
            eq_const_rewrite(&rsub, 7, LIMIT).expect("one raw value masks to the constant");
        assert!(matches!(e, Expr::LocalGet(0)));
        assert_eq!(t, 5 - (7 - (1i128 << 32)));
        // Migration walks through nested elided layers: `(l0 + 3) - 5 == 7` gives `l0 == 9`.
        let nested = bin(
            BinOp::I32Sub,
            bin(BinOp::I32Add, local(0), Expr::I32Const(3)),
            Expr::I32Const(5),
        );
        let (e, _, t) =
            eq_const_rewrite(&nested, 7, LIMIT).expect("one raw value masks to the constant");
        assert!(matches!(e, Expr::LocalGet(0)));
        assert_eq!(t, 9);
        // The wrap comes off like an add/sub layer, leaving its operand in modular context.
        let wrap = Expr::Un(UnOp::I32WrapI64, Box::new(load8u()));
        let (e, ctx, t) =
            eq_const_rewrite(&wrap, 7, LIMIT).expect("one raw value masks to the constant");
        assert!(matches!(e, Expr::Load { .. }));
        assert_eq!(ctx, Modular);
        assert_eq!(t, 7);
        // A site with no layer to remove compares its whole raw form in reducing context.
        // `i64.shr_s` raw is within [-2^63, 2^63), so only the candidate 7 fits.
        let shr = bin(BinOp::I64ShrS, local(0), local(1));
        let (e, ctx, t) =
            eq_const_rewrite(&shr, 7, LIMIT).expect("one raw value masks to the constant");
        assert!(matches!(e, Expr::Bin(BinOp::I64ShrS, ..)));
        assert_eq!(ctx, Reducing);
        assert_eq!(t, 7);
    }

    #[test]
    fn eq_rewrite_against_zero_pins_a_two_sided_sub() {
        // The sub's open interval (-2^32, 2^32) holds exactly one multiple of 2^32: zero itself.
        // So `eqz(x - y)` reads the raw difference.
        let sub = bin(BinOp::I32Sub, local(0), local(1));
        let (e, ctx, t) =
            eq_const_rewrite(&sub, 0, LIMIT).expect("one raw value masks to the constant");
        assert!(matches!(e, Expr::Bin(BinOp::I32Sub, ..)));
        assert_eq!(ctx, Reducing);
        assert_eq!(t, 0);
    }

    #[test]
    fn eq_rewrite_keeps_the_mask_without_one_matching_value() {
        // A two-sided sub spans almost 2^33: both 7 and 7 - 2^32 fit.
        let sub = bin(BinOp::I32Sub, local(0), local(1));
        assert!(eq_const_rewrite(&sub, 7, LIMIT).is_none());
        // A narrow interval missing the constant fits no candidate: the result is statically false.
        // But the operand must still run, so the mask stays.
        let narrow = bin(BinOp::I32Add, load8u(), Expr::I32Const(1));
        assert!(eq_const_rewrite(&narrow, 500, LIMIT).is_none());
        // An expression without a mask is no rewrite site.
        assert!(eq_const_rewrite(&local(0), 7, LIMIT).is_none());
    }
}

#[cfg(test)]
mod dataflow {
    use super::*;
    use dewasm_core::ir::Label;
    use MaskContext::Modular;

    const LIMIT: i128 = 1 << 62;

    fn local(idx: u32) -> Expr {
        Expr::LocalGet(idx)
    }

    fn c32(v: u32) -> Expr {
        Expr::I32Const(v)
    }

    fn bin(op: BinOp, a: Expr, b: Expr) -> Expr {
        Expr::Bin(op, Box::new(a), Box::new(b))
    }

    fn func(locals: Vec<ValType>, temps: Vec<Temp>, body: Vec<Stmt>) -> Func {
        Func {
            type_idx: 0,
            locals,
            temps,
            body,
        }
    }

    fn t32(depth: u32) -> Temp {
        Temp {
            depth,
            ty: ValType::I32,
        }
    }

    #[test]
    fn a_local_with_only_modular_reads_stores_unmasked() {
        let f = func(
            vec![ValType::I32],
            vec![],
            vec![
                Stmt::LocalSet {
                    idx: 1,
                    expr: bin(BinOp::I32Add, local(0), c32(5)),
                },
                Stmt::Return {
                    values: vec![bin(BinOp::I32Add, local(1), c32(1))],
                },
            ],
        );
        let el = Elision::analyze(&[ValType::I32], &f, LIMIT);
        assert!(el.unmasked_local(1));
    }

    #[test]
    fn an_exactly_observed_read_disqualifies_the_local() {
        // Returning the local directly observes its exact stored value: the ABI needs the mask.
        let f = func(
            vec![ValType::I32],
            vec![],
            vec![
                Stmt::LocalSet {
                    idx: 1,
                    expr: bin(BinOp::I32Add, local(0), c32(5)),
                },
                Stmt::Return {
                    values: vec![local(1)],
                },
            ],
        );
        let el = Elision::analyze(&[ValType::I32], &f, LIMIT);
        assert!(!el.unmasked_local(1));
    }

    fn counting_loop(update: Expr) -> Func {
        func(
            vec![ValType::I32],
            vec![],
            vec![
                Stmt::Loop {
                    label: Label {
                        id: 0,
                        referenced: true,
                    },
                    body: vec![
                        Stmt::LocalSet {
                            idx: 1,
                            expr: update,
                        },
                        Stmt::BrIf {
                            cond: local(0),
                            target: BrTarget::Label {
                                label: 0,
                                is_loop: true,
                                assigns: vec![],
                            },
                        },
                    ],
                },
                Stmt::Return {
                    values: vec![bin(BinOp::I32Add, local(1), local(0))],
                },
            ],
        )
    }

    #[test]
    fn a_loop_carried_definition_narrowed_by_and_converges() {
        // l1 = (l1 + 1) & 255 in a loop: the `&` re-narrows every iteration.
        // So the interval settles and the store elides.
        let update = bin(
            BinOp::I32And,
            bin(BinOp::I32Add, local(1), c32(1)),
            c32(255),
        );
        let el = Elision::analyze(&[ValType::I32], &counting_loop(update), LIMIT);
        assert!(el.unmasked_local(1));
    }

    #[test]
    fn a_compounding_loop_carried_definition_is_demoted() {
        // l1 = l1 + 1 in a loop: the unmasked interval grows without bound.
        // So widening pushes it past the limit, and the store keeps its mask.
        let update = bin(BinOp::I32Add, local(1), c32(1));
        let el = Elision::analyze(&[ValType::I32], &counting_loop(update), LIMIT);
        assert!(!el.unmasked_local(1));
    }

    fn copy_pair(read_of_dst: Expr) -> Func {
        func(
            vec![],
            vec![t32(0), t32(1)],
            vec![
                Stmt::Assign {
                    dst: t32(0),
                    expr: bin(BinOp::I32Add, local(0), c32(1)),
                },
                Stmt::Br(BrTarget::Label {
                    label: 0,
                    is_loop: false,
                    assigns: vec![(t32(1), t32(0))],
                }),
                Stmt::Return {
                    values: vec![read_of_dst],
                },
            ],
        )
    }

    #[test]
    fn a_bit_test_under_a_constant_mask_reads_modularly() {
        // `l1 & 1` in a condition observes only bit 0, which congruence preserves.
        // So it does not remove `l1`.
        let f = func(
            vec![ValType::I32],
            vec![],
            vec![
                Stmt::LocalSet {
                    idx: 1,
                    expr: bin(BinOp::I32Add, local(0), c32(5)),
                },
                Stmt::If {
                    label: Label {
                        id: 0,
                        referenced: false,
                    },
                    cond: bin(BinOp::I32And, local(1), c32(1)),
                    then: vec![Stmt::Return {
                        values: vec![c32(0)],
                    }],
                    els: vec![],
                },
                Stmt::Return {
                    values: vec![bin(BinOp::I32Add, local(1), c32(1))],
                },
            ],
        );
        let el = Elision::analyze(&[ValType::I32], &f, LIMIT);
        assert!(el.unmasked_local(1));
    }

    #[test]
    fn a_store_operand_read_counts_as_modular() {
        // The memory units reduce their address and stored-value operands themselves.
        // So reads at those positions leave l1 qualified.
        let f = func(
            vec![ValType::I32],
            vec![],
            vec![
                Stmt::LocalSet {
                    idx: 1,
                    expr: bin(BinOp::I32Add, local(0), c32(5)),
                },
                Stmt::Store {
                    op: dewasm_core::ir::StoreOp::I32Store,
                    addr: local(1),
                    value: local(1),
                    offset: 0,
                },
            ],
        );
        let el = Elision::analyze(&[ValType::I32], &f, LIMIT);
        assert!(el.unmasked_local(1));
    }

    /// One function that sets l1 to `l0 + 5` and then hands l1 to `consumer`.
    fn bulk_read(consumer: Stmt) -> Func {
        func(
            vec![ValType::I32],
            vec![],
            vec![
                Stmt::LocalSet {
                    idx: 1,
                    expr: bin(BinOp::I32Add, local(0), c32(5)),
                },
                consumer,
            ],
        )
    }

    #[test]
    fn a_copy_or_fill_operand_read_counts_as_modular() {
        let copy = bulk_read(Stmt::MemoryCopy {
            dst: local(1),
            src: local(1),
            len: local(1),
        });
        assert!(Elision::analyze(&[ValType::I32], &copy, LIMIT).unmasked_local(1));
        let fill = bulk_read(Stmt::MemoryFill {
            dst: local(1),
            val: local(1),
            len: local(1),
        });
        assert!(Elision::analyze(&[ValType::I32], &fill, LIMIT).unmasked_local(1));
    }

    #[test]
    fn a_memory_init_operand_read_observes_the_exact_value() {
        let init = bulk_read(Stmt::MemoryInit {
            seg: 0,
            dst: local(1),
            src: local(1),
            len: local(1),
        });
        assert!(!Elision::analyze(&[ValType::I32], &init, LIMIT).unmasked_local(1));
    }

    #[test]
    fn a_copy_into_an_observed_temp_disqualifies_the_source() {
        let f = copy_pair(Expr::Temp(t32(1)));
        let el = Elision::analyze(&[ValType::I32], &f, LIMIT);
        assert!(!el.unmasked_temp(t32(1)));
        assert!(!el.unmasked_temp(t32(0)));
    }

    #[test]
    fn a_copy_between_qualifying_temps_stays_unmasked() {
        let f = copy_pair(bin(BinOp::I32Add, Expr::Temp(t32(1)), c32(1)));
        let el = Elision::analyze(&[ValType::I32], &f, LIMIT);
        assert!(el.unmasked_temp(t32(0)));
        assert!(el.unmasked_temp(t32(1)));
    }

    #[test]
    fn an_i64_call_result_breaches_the_limit_and_keeps_masks() {
        let t64 = Temp {
            depth: 0,
            ty: ValType::I64,
        };
        let f = func(
            vec![],
            vec![t64],
            vec![
                Stmt::Call {
                    func: 0,
                    args: vec![],
                    results: vec![t64],
                },
                Stmt::Return {
                    values: vec![bin(BinOp::I64Add, Expr::Temp(t64), Expr::I64Const(1))],
                },
            ],
        );
        let el = Elision::analyze(&[], &f, LIMIT);
        // The full masked i64 width reaches 2^64, past the Fixnum limit.
        // So even a purely modular consumer set cannot clear it.
        assert!(!el.unmasked_temp(t64));
    }

    #[test]
    fn a_tracked_interval_refines_the_expression_guard() {
        // l1 is confined to a byte by its only definition.
        // So a product of two reads elides where masked-width operands would not.
        let f = func(
            vec![ValType::I32],
            vec![],
            vec![
                Stmt::LocalSet {
                    idx: 1,
                    expr: bin(BinOp::I32And, local(0), c32(255)),
                },
                Stmt::Return {
                    values: vec![bin(
                        BinOp::I32Add,
                        bin(BinOp::I32Mul, local(1), local(1)),
                        c32(1),
                    )],
                },
            ],
        );
        let el = Elision::analyze(&[ValType::I32], &f, LIMIT);
        assert!(el.unmasked_local(1));
        let product = bin(BinOp::I32Mul, local(1), local(1));
        assert!(el.elides_mask(&product, Modular));
        assert!(!Elision::none(LIMIT).elides_mask(&product, Modular));
    }
}

/// [`IntModel::Perl`]: the analysis bounds each value as Perl holds it.
#[cfg(test)]
mod perl_model {
    use super::*;
    use MaskContext::{Masked, Modular, Reducing};

    const LIMIT: i128 = 1 << 62;

    fn perl() -> Elision {
        Elision::none_in(IntModel::Perl, LIMIT)
    }

    fn local(idx: u32) -> Expr {
        Expr::LocalGet(idx)
    }

    fn bin(op: BinOp, a: Expr, b: Expr) -> Expr {
        Expr::Bin(op, Box::new(a), Box::new(b))
    }

    fn c32(v: u32) -> Expr {
        Expr::I32Const(v)
    }

    #[test]
    fn a_bitwise_operand_under_a_modular_consumer_is_masked() {
        // `(x - y) | z` feeds an add, so the difference stays masked.
        // Unmasked and negative, it would make `|` yield a word near 2^64, which the add overflows.
        let diff = bin(BinOp::I32Sub, local(0), local(1));
        let or = bin(BinOp::I32Or, diff.clone(), local(2));
        assert_eq!(
            perl().operand_context(BinOp::I32Or, 0, &local(2), Modular),
            Masked
        );
        assert_eq!(
            bin_operand_context(BinOp::I32Or, 0, &local(2), Modular),
            Modular
        );
        assert!(perl().elides_mask(&bin(BinOp::I32Add, or, c32(5)), Modular));
        assert!(!perl().elides_mask(&diff, Masked));
    }

    #[test]
    fn a_bitwise_operand_under_a_reducing_consumer_stays_modular() {
        assert_eq!(
            perl().operand_context(BinOp::I32Or, 0, &local(2), Reducing),
            Modular
        );
        assert_eq!(
            perl().operand_context(BinOp::I32And, 0, &c32(255), Modular),
            Reducing
        );
    }

    #[test]
    fn a_shift_of_a_possibly_negative_operand_is_a_full_word() {
        let shl = bin(
            BinOp::I32Shl,
            bin(BinOp::I32Sub, local(0), local(1)),
            c32(2),
        );
        assert!(elides_mask(&shl, Modular, LIMIT));
        assert!(!perl().elides_mask(&shl, Modular));
        assert!(perl().elides_mask(&shl, Reducing));
    }

    #[test]
    fn a_shift_by_zero_keeps_the_operand_bound() {
        // No `<<` is emitted, so the negative difference stays as it is.
        let shl = bin(
            BinOp::I32Shl,
            bin(BinOp::I32Sub, local(0), local(1)),
            c32(32),
        );
        assert!(perl().elides_mask(&shl, Modular));
    }

    #[test]
    fn an_i64_shift_needs_no_mask_since_perl_wraps_it() {
        let shl = bin(BinOp::I64Shl, local(0), Expr::I64Const(3));
        assert!(perl().elides_mask(&shl, Masked));
        assert!(!elides_mask(&shl, Masked, LIMIT));
    }

    #[test]
    fn helper_sites_carry_no_mask_to_skip() {
        let small = bin(BinOp::I32And, local(0), c32(15));
        for op in [BinOp::I32Mul, BinOp::I32ShrS] {
            let e = bin(op, small.clone(), c32(1));
            assert!(elides_mask(&e, Modular, LIMIT), "{op:?}");
            assert!(!perl().elides_mask(&e, Modular), "{op:?}");
        }
        let sum = bin(BinOp::I64Add, Expr::I64Const(1), Expr::I64Const(2));
        assert!(!perl().elides_mask(&sum, Reducing));
    }

    #[test]
    fn an_unbounded_target_is_unchanged() {
        let el = Elision::none(LIMIT);
        assert_eq!(
            el.operand_context(BinOp::I32Or, 0, &local(2), Modular),
            Modular
        );
    }
}
