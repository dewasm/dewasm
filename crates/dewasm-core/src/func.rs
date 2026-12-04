//! Translate a wasm function body (stack machine) into structured IR.
//! The translation folds expressions at build time.
//!
//! The operand stack is modeled as a stack of `Slot`s.
//! Each pushed value is kept as a *pending* expression with its read/trap `Effects` and node count.
//! It is not materialized into a temp immediately.
//! A pending is spilled to a temp (`sN = <expr>`) only in these cases:
//!
//! - it could observe a later statement's effects;
//! - a temp slot it reads is about to be written (`spill_clobbered`);
//! - it crosses a control-flow boundary;
//! - a consumer would grow it past `MAX_FOLD_SIZE` nodes.
//!
//! Single-use values thus fold directly into their consumer.
//! That cuts the statement count for every backend.
//! Evaluation order and trap points are preserved by the spill discipline.
//! Dead code after an unconditional branch is skipped while tracking block nesting only.

use std::collections::BTreeSet;

use anyhow::Result;
use wasmparser::{BlockType, FunctionBody, Operator};

use crate::debug_line::LineTable;
use crate::feature::Feature;
use crate::ir::{
    self, BinOp, BrTarget, Expr, Label, LoadOp, SourcePos, Stmt, StoreOp, Temp, UnOp, ValType,
};
use crate::module::{unsupported, val_type};

/// Node-count cap for a folded expression tree.
/// Once a consumer would build a tree larger than this, its operands are spilled to temps first.
/// The cap keeps the generated expressions shallow.
/// Deeper ones could exhaust the recursive parser of a target language.
/// Ruby, Python, and similar languages parse expressions recursively and have finite stack budgets.
/// Some backends' inline lowerings duplicate an operand.
/// The cap also bounds the worst-case text growth of those backends.
const MAX_FOLD_SIZE: u32 = 32;

/// Side effects a pending expression carries.
/// They decide when it must be spilled before a later statement.
/// Then it cannot observe that statement's effect, and its own trap fires at the right point.
#[derive(Clone, Copy, Default)]
struct Effects {
    /// Bit mask of read locals with index < 64.
    locals: u64,
    /// A local with index >= 64 is read.
    /// This is a conservative catch-all, so the mask stays a single word.
    any_high_local: bool,
    /// Reads a global.
    globals: bool,
    /// Reads memory (a load) or `memory.size`.
    memory: bool,
    /// May trap (a load, a divide/remainder, or a non-saturating float-to-integer truncation).
    trap: bool,
    /// Deepest temp slot the expression reads, if it reads any.
    /// Temps are keyed by stack depth, and a depth is reused as soon as it is free.
    /// Folding an operator with k operands pushes its result at the depth of its *first* operand.
    /// So a pending at depth d legitimately keeps reading temps at depths above d.
    /// Writing a temp at a depth this pending still reads would silently replace an operand.
    /// So `spill_clobbered` materializes the pending first.
    max_temp_read: Option<u32>,
}

impl Effects {
    fn local(idx: u32) -> Self {
        let mut e = Effects::default();
        e.add_local(idx);
        e
    }

    fn add_local(&mut self, idx: u32) {
        if idx < 64 {
            self.locals |= 1 << idx;
        } else {
            self.any_high_local = true;
        }
    }

    fn merge(&mut self, o: Effects) {
        self.locals |= o.locals;
        self.any_high_local |= o.any_high_local;
        self.globals |= o.globals;
        self.memory |= o.memory;
        self.trap |= o.trap;
        self.max_temp_read = self.max_temp_read.max(o.max_temp_read);
    }

    fn reads_local(&self, idx: u32) -> bool {
        if idx < 64 {
            self.locals & (1 << idx) != 0
        } else {
            self.any_high_local
        }
    }
}

/// A value that has been pushed but not yet materialized into a temp.
struct Pending {
    expr: Expr,
    fx: Effects,
    /// Node count of `expr` (see `MAX_FOLD_SIZE`).
    size: u32,
    /// The source position of the first operator in `expr` that can trap.
    trap_pos: Option<SourcePos>,
}

/// One operand-stack slot.
/// `pending` is `None` once the value has been spilled to its temp.
struct Slot {
    ty: ValType,
    pending: Option<Pending>,
}

pub struct FuncBuilder<'a> {
    module: &'a ir::Module,
    /// Type indices of all defined functions.
    /// The code section is being translated, so `module.funcs` is not yet complete.
    defined_func_types: &'a [u32],
    type_idx: u32,
    /// parameters ++ declared locals
    all_locals: Vec<ValType>,
    num_params: usize,
    stack: Vec<Slot>,
    frames: Vec<Frame>,
    temps: BTreeSet<Temp>,
    next_label: u32,
    result: Option<ir::Func>,
    /// DWARF line table for source back-mapping, when `--dwarf-line` is on.
    /// `None` turns the whole marker path off.
    line_table: Option<&'a LineTable>,
    /// The most recent source position resolved from an operator's offset.
    /// It is resolved while streaming this body.
    /// Updated per operator, then consulted when a statement is emitted.
    /// It holds its last *known* value across offsets that map to nothing.
    /// It is tracked as operators stream, not resolved only for the emit-triggering operator.
    /// The tracking lets a folded expression carry the source line of the operators that built it.
    /// That holds even when its consuming operator sits on a line-table gap.
    /// The function `end` is an example of such an operator.
    cur_pos: Option<SourcePos>,
    /// The last source position emitted as a marker in this function.
    /// Only change points then produce one.
    /// It is per-function: reset for every body.
    last_pos: Option<SourcePos>,
    /// The position of the first operator that can trap in the operands this operator popped.
    /// A statement the operator emits takes it, so a trap in a folded statement maps to its line.
    /// The consuming operator, such as a `local.tee`, can sit on a later line.
    operand_trap_pos: Option<SourcePos>,
}

enum FrameKind {
    Func,
    Block,
    Loop,
    If {
        cond: Expr,
        /// Set when the `else` keyword is reached.
        then_body: Option<Vec<Stmt>>,
    },
    /// `try_table` with at least one catch clause; one without is a plain block.
    /// Clauses are resolved before the frame is pushed.
    /// Their labels are relative to the outer context.
    TryTable {
        catches: Vec<ir::CatchClause>,
    },
}

struct Frame {
    kind: FrameKind,
    label_id: u32,
    /// Stack height at entry, with block parameters below it kept in place.
    base: usize,
    params: Vec<ValType>,
    results: Vec<ValType>,
    /// Code from here to the end of the frame cannot be reached.
    unreachable: bool,
    /// The whole frame is inside dead code; emits nothing.
    entered_dead: bool,
    /// Some `br` targets this frame's label.
    referenced: bool,
    stmts: Vec<Stmt>,
}

impl<'a> FuncBuilder<'a> {
    pub fn new(module: &'a ir::Module, defined_func_types: &'a [u32], type_idx: u32) -> Self {
        let ty = &module.types[type_idx as usize];
        FuncBuilder {
            module,
            defined_func_types,
            type_idx,
            all_locals: ty.params.clone(),
            num_params: ty.params.len(),
            stack: Vec::new(),
            frames: Vec::new(),
            temps: BTreeSet::new(),
            next_label: 0,
            result: None,
            line_table: None,
            cur_pos: None,
            last_pos: None,
            operand_trap_pos: None,
        }
    }

    /// Attach the DWARF line table so `emit` injects source-position markers.
    /// A no-op with `None` (the default), keeping non-`--dwarf-line` output byte-identical.
    pub fn with_line_table(mut self, line_table: Option<&'a LineTable>) -> Self {
        self.line_table = line_table;
        self
    }

    pub fn translate(mut self, body: &FunctionBody<'_>) -> Result<ir::Func> {
        for local in body.get_locals_reader()? {
            let (count, ty) = local?;
            let ty = val_type(ty)?;
            for _ in 0..count {
                self.all_locals.push(ty);
            }
        }

        let func_results = self.module.types[self.type_idx as usize].results.clone();
        self.push_frame(FrameKind::Func, Vec::new(), func_results);

        let mut reader = body.get_operators_reader()?;
        while !self.frames.is_empty() {
            let (op, offset) = reader.read_with_offset()?;
            self.track_source_pos(offset);
            self.operand_trap_pos = None;
            self.op(op)?;
        }

        Ok(self.result.take().expect("function body finished"))
    }

    fn cur(&mut self) -> &mut Frame {
        self.frames.last_mut().expect("frame stack is not empty")
    }

    /// Emit a statement built from the operands the current operator popped.
    /// A call maps to the line of its `call`, which is the line of every frame that calls.
    /// Any other statement maps to its first operator that can trap.
    fn emit(&mut self, stmt: Stmt) {
        let pos = match stmt {
            Stmt::Call { .. }
            | Stmt::CallIndirect { .. }
            | Stmt::ReturnCall { .. }
            | Stmt::ReturnCallIndirect { .. } => None,
            _ => self.operand_trap_pos,
        };
        self.emit_at(pos, stmt);
    }

    /// Push a structured statement at its `end`, with no marker.
    /// A marker here would sit above the statement's body in the text, before the body's markers.
    /// It would then move the first statements of the body to its position.
    /// So the markers stay in text order, which change points need.
    fn push_structured(&mut self, stmt: Stmt) {
        self.cur().stmts.push(stmt);
    }

    /// Emit a statement at `pos`.
    /// `None` takes the current operator's position.
    fn emit_at(&mut self, pos: Option<SourcePos>, stmt: Stmt) {
        if let Some(marker) = self.source_marker(pos) {
            self.cur().stmts.push(marker);
        }
        self.cur().stmts.push(stmt);
    }

    /// Resolve `offset` (an operator's module-file position) against the line table.
    /// Remember it as the current source position, so the next emitted statement can carry it.
    /// An offset that maps to nothing keeps the last known position.
    /// Such an offset is a line-table gap or an `end_sequence` boundary.
    /// It does not clear it.
    /// A no-op without a line table.
    fn track_source_pos(&mut self, offset: u64) {
        let Some(table) = self.line_table else {
            return;
        };
        if let Some(pos) = table.lookup(offset) {
            self.cur_pos = Some(pos);
        }
    }

    /// The [`Stmt::SourceLine`] marker to place before the statement about to be emitted.
    /// The statement is at `pos`, or at the current operator's position for `None`.
    /// `None` when that position equals the last marker emitted (change points only).
    /// Also `None` when back-mapping is off.
    fn source_marker(&mut self, pos: Option<SourcePos>) -> Option<Stmt> {
        self.line_table?;
        let pos = pos.or(self.cur_pos)?;
        if self.last_pos == Some(pos) {
            return None;
        }
        self.last_pos = Some(pos);
        Some(Stmt::SourceLine(pos))
    }

    /// Push a value that is materialized immediately.
    /// Those are the ones that never fold (call results, `memory.grow`), and `spill`'s.
    fn push_temp(&mut self, ty: ValType) -> Temp {
        let depth = self.stack.len() as u32;
        self.spill_clobbered(depth);
        let temp = Temp { depth, ty };
        self.temps.insert(temp);
        self.stack.push(Slot { ty, pending: None });
        temp
    }

    fn push_pending(&mut self, ty: ValType, expr: Expr, fx: Effects, size: u32) {
        let own_trap_pos = if fx.trap { self.cur_pos } else { None };
        let trap_pos = self.operand_trap_pos.or(own_trap_pos);
        self.stack.push(Slot {
            ty,
            pending: Some(Pending {
                expr,
                fx,
                size,
                trap_pos,
            }),
        });
    }

    /// Pop the top operand.
    /// Operators pop from the top down, so `operand_trap_pos` ends at the deepest operand's.
    /// That is the first in evaluation order.
    fn pop_expr(&mut self) -> (Expr, Effects, u32) {
        let slot = self.stack.pop().expect("value stack is not empty");
        match slot.pending {
            Some(p) => {
                self.operand_trap_pos = p.trap_pos.or(self.operand_trap_pos);
                (p.expr, p.fx, p.size)
            }
            None => {
                let depth = self.stack.len() as u32;
                (
                    Expr::Temp(Temp { depth, ty: slot.ty }),
                    Effects {
                        max_temp_read: Some(depth),
                        ..Effects::default()
                    },
                    1,
                )
            }
        }
    }

    fn slot_size(&self, idx: usize) -> u32 {
        self.stack[idx].pending.as_ref().map_or(1, |p| p.size)
    }

    fn slot_traps(&self, idx: usize) -> bool {
        self.stack[idx].pending.as_ref().is_some_and(|p| p.fx.trap)
    }

    fn spill(&mut self, idx: usize) {
        if self.stack[idx].pending.is_none() {
            return;
        }
        self.spill_clobbered(idx as u32);
        let ty = self.stack[idx].ty;
        let p = self.stack[idx]
            .pending
            .take()
            .expect("the pending is still there");
        let temp = Temp {
            depth: idx as u32,
            ty,
        };
        self.temps.insert(temp);
        self.emit_at(
            p.trap_pos,
            Stmt::Assign {
                dst: temp,
                expr: p.expr,
            },
        );
    }

    /// A temp at depth `depth` (or above) is about to be written.
    /// Spill every pending that still reads a temp that deep.
    /// Its operand is then read before the write replaces it.
    /// Every temp write goes through `push_temp` (results of a call, `memory.grow`).
    /// Or it goes through `spill` (the assignment it emits).
    /// So those two call this, and nothing else has to.
    ///
    /// Only slots below `depth` can be at risk.
    /// A pending at depth d is built from slots at depths >= d.
    /// So it never reads a temp below its own slot.
    /// Spilling one of them writes its own, shallower temp, which is why `spill` re-enters here.
    /// The recursion walks strictly down the stack, and each level emits before its caller.
    /// That keeps the assignments in ascending depth (= wasm evaluation) order.
    fn spill_clobbered(&mut self, depth: u32) {
        for idx in 0..self.stack.len().min(depth as usize) {
            let hit = self.stack[idx]
                .pending
                .as_ref()
                .is_some_and(|p| p.fx.max_temp_read.is_some_and(|d| d >= depth));
            if hit {
                self.spill(idx);
            }
        }
    }

    /// Spill every pending whose effects match `pred`, in ascending depth order.
    /// That is wasm evaluation order, so their statements and traps land in the right sequence.
    fn spill_if(&mut self, pred: impl Fn(&Effects) -> bool) {
        for idx in 0..self.stack.len() {
            let hit = match &self.stack[idx].pending {
                Some(p) => pred(&p.fx),
                None => false,
            };
            if hit {
                self.spill(idx);
            }
        }
    }

    fn spill_all(&mut self) {
        for idx in 0..self.stack.len() {
            self.spill(idx);
        }
    }

    fn top_ty(&self) -> ValType {
        self.stack.last().expect("value stack is not empty").ty
    }

    fn un(&mut self, op: UnOp, res: ValType) {
        let top = self.stack.len() - 1;
        if self.slot_size(top) + 1 > MAX_FOLD_SIZE {
            self.spill(top);
        }
        let (a, mut fx, size) = self.pop_expr();
        if un_traps(op) {
            fx.trap = true;
        }
        self.push_pending(res, Expr::Un(op, Box::new(a)), fx, size + 1);
    }

    fn bin(&mut self, op: BinOp, res: ValType) {
        let b_idx = self.stack.len() - 1;
        let a_idx = b_idx - 1;
        if self.slot_size(a_idx) + self.slot_size(b_idx) + 1 > MAX_FOLD_SIZE {
            self.spill(a_idx);
            self.spill(b_idx);
        }
        let (b, fxb, sb) = self.pop_expr();
        let (a, fxa, sa) = self.pop_expr();
        let mut fx = fxa;
        fx.merge(fxb);
        if bin_traps(op) {
            fx.trap = true;
        }
        self.push_pending(
            res,
            Expr::Bin(op, Box::new(a), Box::new(b)),
            fx,
            sa + sb + 1,
        );
    }

    fn load(&mut self, op: LoadOp, res: ValType, memarg: &wasmparser::MemArg) {
        let top = self.stack.len() - 1;
        if self.slot_size(top) + 1 > MAX_FOLD_SIZE {
            self.spill(top);
        }
        let (addr, mut fx, size) = self.pop_expr();
        fx.memory = true;
        fx.trap = true;
        self.push_pending(
            res,
            Expr::Load {
                op,
                addr: Box::new(addr),
                offset: memarg.offset,
            },
            fx,
            size + 1,
        );
    }

    fn store(&mut self, op: StoreOp, memarg: &wasmparser::MemArg) {
        let (value, _, _) = self.pop_expr();
        let (addr, _, _) = self.pop_expr();
        // The store writes memory; earlier memory reads and pending traps must be resolved first.
        self.spill_if(|fx| fx.memory || fx.trap);
        self.emit(Stmt::Store {
            op,
            addr,
            value,
            offset: memarg.offset,
        });
    }

    fn select(&mut self) {
        // Stack: [`then`, `els`, `cond`] with `cond` on top.
        // The backends lower Select to a conditionally-evaluated ternary.
        // Wasm evaluates both arms before selecting.
        // So a trapping `then`/`els` arm must be spilled to keep its trap.
        // The `cond` folds freely.
        let n = self.stack.len();
        let cond_i = n - 1;
        let els_i = n - 2;
        let then_i = n - 3;
        let ty = self.stack[then_i].ty;
        let total = self.slot_size(then_i) + self.slot_size(els_i) + self.slot_size(cond_i) + 1;
        if total > MAX_FOLD_SIZE {
            self.spill(then_i);
            self.spill(els_i);
            self.spill(cond_i);
        } else {
            if self.slot_traps(then_i) {
                self.spill(then_i);
            }
            if self.slot_traps(els_i) {
                self.spill(els_i);
            }
        }
        let (cond, fxc, sc) = self.pop_expr();
        let (els, fxe, se) = self.pop_expr();
        let (then, fxt, st) = self.pop_expr();
        let mut fx = fxt;
        fx.merge(fxe);
        fx.merge(fxc);
        self.push_pending(
            ty,
            Expr::Select {
                cond: Box::new(cond),
                then: Box::new(then),
                els: Box::new(els),
            },
            fx,
            st + se + sc + 1,
        );
    }

    fn push_frame(&mut self, kind: FrameKind, params: Vec<ValType>, results: Vec<ValType>) {
        let label_id = self.next_label;
        self.next_label += 1;
        self.frames.push(Frame {
            kind,
            label_id,
            base: self.stack.len() - params.len(),
            params,
            results,
            unreachable: false,
            entered_dead: false,
            referenced: false,
            stmts: Vec::new(),
        });
    }

    fn block_type(&self, bt: BlockType) -> Result<(Vec<ValType>, Vec<ValType>)> {
        Ok(match bt {
            BlockType::Empty => (Vec::new(), Vec::new()),
            BlockType::Type(ty) => (Vec::new(), vec![val_type(ty)?]),
            BlockType::FuncType(idx) => {
                let ty = &self.module.types[idx as usize];
                (ty.params.clone(), ty.results.clone())
            }
        })
    }

    fn func_type_of(&self, func_idx: u32) -> &ir::FuncType {
        let idx = func_idx as usize;
        let imports = self.module.imported_funcs.len();
        let ty_idx = if idx < imports {
            self.module.imported_funcs[idx].type_idx
        } else {
            self.defined_func_types[idx - imports]
        };
        &self.module.types[ty_idx as usize]
    }

    /// Resolve one `try_table` catch clause.
    /// The exception payload is the tag's parameters, plus the `exnref` for the `_ref` kinds.
    /// It is written into the target frame's slots directly.
    /// That is the same arithmetic as [`Self::branch_target`], sourced from the exception.
    /// Since the source is not the stack, the branch itself carries no assigns.
    /// Called before the `try_table` frame is pushed.
    /// That is because the specification validates catch labels against the outer context.
    fn catch_clause(
        &mut self,
        captures_exnref: bool,
        tag: Option<u32>,
        relative_depth: u32,
    ) -> ir::CatchClause {
        let mut payload: Vec<ValType> = tag
            .map(|t| self.module.tag_params(t).to_vec())
            .unwrap_or_default();
        if captures_exnref {
            payload.push(ValType::ExnRef);
        }
        let idx = self.frames.len() - 1 - relative_depth as usize;
        let (base, is_loop, is_func, label_id) = {
            let frame = &self.frames[idx];
            match frame.kind {
                FrameKind::Func => (0, false, true, 0),
                FrameKind::Loop => (frame.base, true, false, frame.label_id),
                _ => (frame.base, false, false, frame.label_id),
            }
        };
        let value_temps: Vec<Temp> = payload
            .iter()
            .enumerate()
            .map(|(i, ty)| Temp {
                depth: (base + i) as u32,
                ty: *ty,
            })
            .collect();
        for t in &value_temps {
            self.temps.insert(*t);
        }
        let exn_temp = captures_exnref.then(|| {
            *value_temps
                .last()
                .expect("a _ref payload ends in the exnref")
        });
        let target = if is_func {
            BrTarget::Return {
                values: value_temps.iter().map(|t| Expr::Temp(*t)).collect(),
            }
        } else {
            self.frames[idx].referenced = true;
            BrTarget::Label {
                label: label_id,
                is_loop,
                assigns: Vec::new(),
            }
        };
        ir::CatchClause {
            tag,
            value_temps,
            exn_temp,
            target,
        }
    }

    /// Resolve a branch depth into a target.
    /// Compute the moves from the current stack top into the target frame's slots.
    /// Those are its result slots, or its parameter slots for a loop.
    /// Marks the target label as referenced.
    /// The caller must have spilled the stack first, so the sources read from materialized temps.
    fn branch_target(&mut self, relative_depth: u32) -> BrTarget {
        let idx = self.frames.len() - 1 - relative_depth as usize;
        let (arity_tys, base, is_loop, is_func, label_id) = {
            let frame = &self.frames[idx];
            match frame.kind {
                FrameKind::Func => (frame.results.clone(), 0, false, true, 0),
                FrameKind::Loop => (
                    frame.params.clone(),
                    frame.base,
                    true,
                    false,
                    frame.label_id,
                ),
                _ => (
                    frame.results.clone(),
                    frame.base,
                    false,
                    false,
                    frame.label_id,
                ),
            }
        };
        let arity = arity_tys.len();
        if is_func {
            let values = (0..arity)
                .map(|i| {
                    Expr::Temp(Temp {
                        depth: (self.stack.len() - arity + i) as u32,
                        ty: arity_tys[i],
                    })
                })
                .collect();
            return BrTarget::Return { values };
        }
        let mut assigns = Vec::new();
        for (i, ty) in arity_tys.iter().enumerate() {
            let src = Temp {
                depth: (self.stack.len() - arity + i) as u32,
                ty: *ty,
            };
            let dst = Temp {
                depth: (base + i) as u32,
                ty: *ty,
            };
            if src != dst {
                self.temps.insert(dst);
                assigns.push((dst, src));
            }
        }
        self.frames[idx].referenced = true;
        BrTarget::Label {
            label: label_id,
            is_loop,
            assigns,
        }
    }

    fn handle_else(&mut self) {
        // Materialize the then-branch's fallthrough values into the frame's result slots.
        // Do it before capturing its body.
        // Skipped when the then branch ended unreachable (its stack shape is out of date).
        if !self.cur().unreachable {
            self.spill_all();
        }
        let base = self.cur().base;
        let params = self.cur().params.clone();
        let then_body = std::mem::take(&mut self.cur().stmts);
        match &mut self.cur().kind {
            FrameKind::If {
                then_body: slot, ..
            } => *slot = Some(then_body),
            _ => unreachable!("else outside of if"),
        }
        self.stack.truncate(base);
        for ty in params {
            self.push_temp(ty);
        }
        self.cur().unreachable = false;
    }

    fn handle_end(&mut self) {
        // Spill the frame's live values into its own body before it is popped.
        // Then control-boundary-crossing temps are materialized.
        // The function frame folds its fallthrough return instead.
        let is_func = matches!(self.cur().kind, FrameKind::Func);
        if !self.cur().entered_dead && !self.cur().unreachable && !is_func {
            self.spill_all();
        }

        let frame = self.frames.pop().expect("frame stack is not empty");
        if frame.entered_dead {
            // The whole frame was dead code.
            // The parent stays unreachable, and the stack was never touched.
            return;
        }

        match frame.kind {
            FrameKind::Func => {
                let mut body = frame.stmts;
                if !frame.unreachable {
                    let arity = frame.results.len();
                    let mut values = vec![Expr::I32Const(0); arity];
                    for i in (0..arity).rev() {
                        values[i] = self.pop_expr().0;
                    }
                    // The fallthrough return does not route through `emit`.
                    // So add its source marker here too.
                    // Folded bodies frequently collapse to just this statement.
                    if let Some(marker) = self.source_marker(self.operand_trap_pos) {
                        body.push(marker);
                    }
                    body.push(Stmt::Return { values });
                }
                let mut temps: Vec<Temp> = self.temps.iter().copied().collect();
                temps.sort();
                self.result = Some(ir::Func {
                    type_idx: self.type_idx,
                    locals: self.all_locals[self.num_params..].to_vec(),
                    temps,
                    body,
                });
            }
            kind => {
                // Fallthrough values already live at the result slots.
                // Formally rebuild the stack shape for the parent frame.
                self.stack.truncate(frame.base);
                for ty in &frame.results {
                    self.push_temp(*ty);
                }
                match kind {
                    FrameKind::Block => {
                        let label = Label {
                            id: frame.label_id,
                            referenced: frame.referenced,
                        };
                        if frame.referenced {
                            self.push_structured(Stmt::Block {
                                label,
                                body: frame.stmts,
                            });
                        } else {
                            // Nobody branches here: splice the body into the parent.
                            self.cur().stmts.extend(frame.stmts);
                        }
                    }
                    FrameKind::Loop => {
                        let label = Label {
                            id: frame.label_id,
                            referenced: frame.referenced,
                        };
                        if frame.referenced {
                            self.push_structured(Stmt::Loop {
                                label,
                                body: frame.stmts,
                            });
                        } else {
                            // No back edge: the loop body runs exactly once.
                            self.cur().stmts.extend(frame.stmts);
                        }
                    }
                    FrameKind::If { cond, then_body } => {
                        let label = Label {
                            id: frame.label_id,
                            referenced: frame.referenced,
                        };
                        let (then, els) = match then_body {
                            Some(then) => (then, frame.stmts),
                            None => (frame.stmts, Vec::new()),
                        };
                        self.push_structured(Stmt::If {
                            label,
                            cond,
                            then,
                            els,
                        });
                    }
                    FrameKind::TryTable { catches } => {
                        // Always emitted, never spliced, even if nothing branches to its own label.
                        // The catch clauses matter in that case too.
                        self.push_structured(Stmt::TryTable {
                            label: Label {
                                id: frame.label_id,
                                referenced: frame.referenced,
                            },
                            catches,
                            body: frame.stmts,
                        });
                    }
                    FrameKind::Func => unreachable!("func frame handled above"),
                }
            }
        }
    }

    fn op(&mut self, op: Operator<'_>) -> Result<()> {
        use ValType::*;

        // Skip dead code, only tracking block structure.
        if self.cur().unreachable {
            match op {
                Operator::Block { .. }
                | Operator::Loop { .. }
                | Operator::If { .. }
                | Operator::TryTable { .. } => {
                    self.push_frame(FrameKind::Block, Vec::new(), Vec::new());
                    let frame = self.cur();
                    frame.entered_dead = true;
                    frame.unreachable = true;
                    return Ok(());
                }
                Operator::Else => {
                    if self.cur().entered_dead {
                        return Ok(());
                    }
                    self.handle_else();
                    return Ok(());
                }
                Operator::End => {
                    self.handle_end();
                    return Ok(());
                }
                _ => return Ok(()),
            }
        }

        match op {
            // control flow
            Operator::Nop => {}
            Operator::Unreachable => {
                // A pending OOB load must trap with its own message before the "unreachable" trap.
                // So resolve trapping pendings first.
                self.spill_if(|fx| fx.trap);
                self.emit(Stmt::Unreachable);
                self.cur().unreachable = true;
            }
            Operator::Block { blockty } => {
                let (params, results) = self.block_type(blockty)?;
                self.spill_all();
                self.push_frame(FrameKind::Block, params, results);
            }
            Operator::Loop { blockty } => {
                let (params, results) = self.block_type(blockty)?;
                self.spill_all();
                self.push_frame(FrameKind::Loop, params, results);
            }
            Operator::If { blockty } => {
                let (cond, _, _) = self.pop_expr();
                let cond_pos = self.operand_trap_pos;
                let (params, results) = self.block_type(blockty)?;
                self.spill_all();
                // The `if` statement is pushed at its `end`, right after this marker.
                // So the marker is the one that the condition's line follows.
                if let Some(marker) = self.source_marker(cond_pos) {
                    self.cur().stmts.push(marker);
                }
                self.push_frame(
                    FrameKind::If {
                        cond,
                        then_body: None,
                    },
                    params,
                    results,
                );
            }
            Operator::Else => self.handle_else(),
            Operator::End => self.handle_end(),
            Operator::TryTable { try_table } => {
                let (params, results) = self.block_type(try_table.ty)?;
                self.spill_all();
                if try_table.catches.is_empty() {
                    // A `try_table` without catch clauses is exactly a block.
                    self.push_frame(FrameKind::Block, params, results);
                } else {
                    let catches = try_table
                        .catches
                        .iter()
                        .map(|c| match *c {
                            wasmparser::Catch::One { tag, label } => {
                                self.catch_clause(false, Some(tag), label)
                            }
                            wasmparser::Catch::OneRef { tag, label } => {
                                self.catch_clause(true, Some(tag), label)
                            }
                            wasmparser::Catch::All { label } => {
                                self.catch_clause(false, None, label)
                            }
                            wasmparser::Catch::AllRef { label } => {
                                self.catch_clause(true, None, label)
                            }
                        })
                        .collect();
                    self.push_frame(FrameKind::TryTable { catches }, params, results);
                }
            }
            Operator::Throw { tag_index } => {
                let arity = self.module.tag_params(tag_index).len();
                let mut args = vec![Expr::I32Const(0); arity];
                for i in (0..arity).rev() {
                    args[i] = self.pop_expr().0;
                }
                // A deeper pending that traps is evaluated before the throw in wasm.
                // The throw loses it, so flush it first.
                self.spill_if(|fx| fx.trap);
                self.emit(Stmt::Throw {
                    tag: tag_index,
                    args,
                });
                self.cur().unreachable = true;
            }
            Operator::ThrowRef => {
                let (exn, _, _) = self.pop_expr();
                self.spill_if(|fx| fx.trap);
                self.emit(Stmt::ThrowRef { exn });
                self.cur().unreachable = true;
            }
            Operator::Br { relative_depth } => {
                let idx = self.frames.len() - 1 - relative_depth as usize;
                if matches!(self.frames[idx].kind, FrameKind::Func) {
                    // A branch to the function frame is a return: fold the values.
                    // First flush any deeper trapping pending.
                    // Wasm would have evaluated it before the branch.
                    let arity = self.frames[idx].results.len();
                    let mut values = vec![Expr::I32Const(0); arity];
                    for i in (0..arity).rev() {
                        values[i] = self.pop_expr().0;
                    }
                    self.spill_if(|fx| fx.trap);
                    self.emit(Stmt::Br(BrTarget::Return { values }));
                } else {
                    self.spill_all();
                    let target = self.branch_target(relative_depth);
                    self.emit(Stmt::Br(target));
                }
                self.cur().unreachable = true;
            }
            Operator::BrIf { relative_depth } => {
                let (cond, _, _) = self.pop_expr();
                // A not-taken `br_if` must leave the operands reusable.
                // `branch_target` reads them at canonical depths, so materialize the whole stack.
                // Return values are not folded under `br_if`.
                // The not-taken path would double-consume them.
                self.spill_all();
                let target = self.branch_target(relative_depth);
                self.emit(Stmt::BrIf { cond, target });
            }
            Operator::BrTable { targets } => {
                let (index, _, _) = self.pop_expr();
                self.spill_all();
                let mut resolved = Vec::new();
                for depth in targets.targets() {
                    resolved.push(self.branch_target(depth?));
                }
                let default = self.branch_target(targets.default());
                self.emit(Stmt::BrTable {
                    index,
                    targets: resolved,
                    default,
                });
                self.cur().unreachable = true;
            }
            Operator::Return => {
                let arity = self.frames[0].results.len();
                let mut values = vec![Expr::I32Const(0); arity];
                for i in (0..arity).rev() {
                    values[i] = self.pop_expr().0;
                }
                self.spill_if(|fx| fx.trap);
                self.emit(Stmt::Return { values });
                self.cur().unreachable = true;
            }
            Operator::Call { function_index } => {
                let ty = self.func_type_of(function_index).clone();
                // A call can read/write globals and memory and can trap.
                // Pending values that observe any of those must be spilled.
                // Pure-local arguments survive and fold into the call.
                self.spill_if(|fx| fx.globals || fx.memory || fx.trap);
                let mut args = vec![Expr::I32Const(0); ty.params.len()];
                for i in (0..ty.params.len()).rev() {
                    args[i] = self.pop_expr().0;
                }
                let results = ty.results.iter().map(|ty| self.push_temp(*ty)).collect();
                self.emit(Stmt::Call {
                    func: function_index,
                    args,
                    results,
                });
            }
            Operator::ReturnCall { function_index } => {
                let ty = self.func_type_of(function_index).clone();
                self.spill_if(|fx| fx.globals || fx.memory || fx.trap);
                let mut args = vec![Expr::I32Const(0); ty.params.len()];
                for i in (0..ty.params.len()).rev() {
                    args[i] = self.pop_expr().0;
                }
                self.emit(Stmt::ReturnCall {
                    func: function_index,
                    args,
                });
                self.cur().unreachable = true;
            }
            Operator::ReturnCallIndirect {
                type_index,
                table_index,
            } => {
                self.spill_if(|fx| fx.globals || fx.memory || fx.trap);
                let ty = self.module.types[type_index as usize].clone();
                let (index, _, _) = self.pop_expr();
                let mut args = vec![Expr::I32Const(0); ty.params.len()];
                for i in (0..ty.params.len()).rev() {
                    args[i] = self.pop_expr().0;
                }
                self.emit(Stmt::ReturnCallIndirect {
                    type_idx: type_index,
                    table_index,
                    index,
                    args,
                });
                self.cur().unreachable = true;
            }
            Operator::CallIndirect {
                type_index,
                table_index,
                ..
            } => {
                // Spill operands with effects (and deeper pendings) first.
                // This preserves wasm order and makes the remaining index/argument fragments pure.
                // A backend may evaluate the index before the arguments.
                // It then cannot reorder an observable effect.
                self.spill_if(|fx| fx.globals || fx.memory || fx.trap);
                let ty = self.module.types[type_index as usize].clone();
                let (index, _, _) = self.pop_expr();
                let mut args = vec![Expr::I32Const(0); ty.params.len()];
                for i in (0..ty.params.len()).rev() {
                    args[i] = self.pop_expr().0;
                }
                let results = ty.results.iter().map(|ty| self.push_temp(*ty)).collect();
                self.emit(Stmt::CallIndirect {
                    type_idx: type_index,
                    table_index,
                    index,
                    args,
                    results,
                });
            }
            Operator::Drop => {
                // A dropped value with a pending trap must still evaluate so the trap fires.
                // A pure one is dropped.
                let top = self.stack.len() - 1;
                if self.slot_traps(top) {
                    self.spill(top);
                }
                self.pop_expr();
            }
            Operator::TypedSelect { ty } => {
                // A numeric typed select is a select that states its type.
                // A reference-typed one is a reference-types construct.
                val_type(ty)?;
                self.select();
            }
            Operator::Select => self.select(),

            // locals and globals
            Operator::LocalGet { local_index } => {
                let ty = self.all_locals[local_index as usize];
                self.push_pending(
                    ty,
                    Expr::LocalGet(local_index),
                    Effects::local(local_index),
                    1,
                );
            }
            Operator::LocalSet { local_index } => {
                let (value, _, _) = self.pop_expr();
                // Earlier pendings that read this local must observe its old value.
                // So spill them before the assignment.
                self.spill_if(|fx| fx.reads_local(local_index));
                self.emit(Stmt::LocalSet {
                    idx: local_index,
                    expr: value,
                });
            }
            Operator::LocalTee { local_index } => {
                let ty = self.top_ty();
                let (value, _, _) = self.pop_expr();
                self.spill_if(|fx| fx.reads_local(local_index));
                self.emit(Stmt::LocalSet {
                    idx: local_index,
                    expr: value,
                });
                // The value stays on the stack.
                // A later `local.set` on the same local spills this via the reads-local rule.
                self.push_pending(
                    ty,
                    Expr::LocalGet(local_index),
                    Effects::local(local_index),
                    1,
                );
            }
            Operator::GlobalGet { global_index } => {
                let ty = self.module.global_type(global_index);
                let fx = Effects {
                    globals: true,
                    ..Effects::default()
                };
                self.push_pending(ty, Expr::GlobalGet(global_index), fx, 1);
            }
            Operator::GlobalSet { global_index } => {
                let (value, _, _) = self.pop_expr();
                // Post-trap global state is observable (the specification asserts it).
                // So spill both global reads and trapping pendings first.
                self.spill_if(|fx| fx.globals || fx.trap);
                self.emit(Stmt::GlobalSet {
                    idx: global_index,
                    expr: value,
                });
            }

            // memory
            Operator::I32Load { memarg } => self.load(LoadOp::I32Load, I32, &memarg),
            Operator::I64Load { memarg } => self.load(LoadOp::I64Load, I64, &memarg),
            Operator::F32Load { memarg } => self.load(LoadOp::F32Load, F32, &memarg),
            Operator::F64Load { memarg } => self.load(LoadOp::F64Load, F64, &memarg),
            Operator::I32Load8S { memarg } => self.load(LoadOp::I32Load8S, I32, &memarg),
            Operator::I32Load8U { memarg } => self.load(LoadOp::I32Load8U, I32, &memarg),
            Operator::I32Load16S { memarg } => self.load(LoadOp::I32Load16S, I32, &memarg),
            Operator::I32Load16U { memarg } => self.load(LoadOp::I32Load16U, I32, &memarg),
            Operator::I64Load8S { memarg } => self.load(LoadOp::I64Load8S, I64, &memarg),
            Operator::I64Load8U { memarg } => self.load(LoadOp::I64Load8U, I64, &memarg),
            Operator::I64Load16S { memarg } => self.load(LoadOp::I64Load16S, I64, &memarg),
            Operator::I64Load16U { memarg } => self.load(LoadOp::I64Load16U, I64, &memarg),
            Operator::I64Load32S { memarg } => self.load(LoadOp::I64Load32S, I64, &memarg),
            Operator::I64Load32U { memarg } => self.load(LoadOp::I64Load32U, I64, &memarg),
            Operator::I32Store { memarg } => self.store(StoreOp::I32Store, &memarg),
            Operator::I64Store { memarg } => self.store(StoreOp::I64Store, &memarg),
            Operator::F32Store { memarg } => self.store(StoreOp::F32Store, &memarg),
            Operator::F64Store { memarg } => self.store(StoreOp::F64Store, &memarg),
            Operator::I32Store8 { memarg } => self.store(StoreOp::I32Store8, &memarg),
            Operator::I32Store16 { memarg } => self.store(StoreOp::I32Store16, &memarg),
            Operator::I64Store8 { memarg } => self.store(StoreOp::I64Store8, &memarg),
            Operator::I64Store16 { memarg } => self.store(StoreOp::I64Store16, &memarg),
            Operator::I64Store32 { memarg } => self.store(StoreOp::I64Store32, &memarg),
            Operator::MemorySize { .. } => {
                let fx = Effects {
                    memory: true,
                    ..Effects::default()
                };
                self.push_pending(I32, Expr::MemorySize, fx, 1);
            }
            Operator::MemoryGrow { .. } => {
                let (delta, _, _) = self.pop_expr();
                self.spill_if(|fx| fx.memory || fx.trap);
                let dst = self.push_temp(I32);
                self.emit(Stmt::MemoryGrow { dst, delta });
            }
            Operator::MemoryCopy { .. } => {
                let (len, _, _) = self.pop_expr();
                let (src, _, _) = self.pop_expr();
                let (dst, _, _) = self.pop_expr();
                self.spill_if(|fx| fx.memory || fx.trap);
                self.emit(Stmt::MemoryCopy { dst, src, len });
            }
            Operator::MemoryFill { .. } => {
                let (len, _, _) = self.pop_expr();
                let (val, _, _) = self.pop_expr();
                let (dst, _, _) = self.pop_expr();
                self.spill_if(|fx| fx.memory || fx.trap);
                self.emit(Stmt::MemoryFill { dst, val, len });
            }
            Operator::MemoryInit { data_index, .. } => {
                let (len, _, _) = self.pop_expr();
                let (src, _, _) = self.pop_expr();
                let (dst, _, _) = self.pop_expr();
                self.spill_if(|fx| fx.memory || fx.trap);
                self.emit(Stmt::MemoryInit {
                    seg: data_index,
                    dst,
                    src,
                    len,
                });
            }
            Operator::DataDrop { data_index } => {
                self.emit(Stmt::DataDrop { seg: data_index });
            }
            Operator::TableInit { elem_index, table } => {
                let (len, _, _) = self.pop_expr();
                let (src, _, _) = self.pop_expr();
                let (dst, _, _) = self.pop_expr();
                self.spill_if(|fx| fx.memory || fx.trap);
                self.emit(Stmt::TableInit {
                    seg: elem_index,
                    table_index: table,
                    dst,
                    src,
                    len,
                });
            }
            Operator::TableCopy {
                dst_table,
                src_table,
            } => {
                let (len, _, _) = self.pop_expr();
                let (src, _, _) = self.pop_expr();
                let (dst, _, _) = self.pop_expr();
                self.spill_if(|fx| fx.memory || fx.trap);
                self.emit(Stmt::TableCopy {
                    dst_table,
                    src_table,
                    dst,
                    src,
                    len,
                });
            }
            Operator::ElemDrop { elem_index } => {
                self.emit(Stmt::ElemDrop { seg: elem_index });
            }

            // Reference types: the `Validator` accepts the encoding.
            // Every actual construct is rejected.
            // `features()` keeps the bit for overlong `call_indirect` immediates.
            Operator::RefNull { .. }
            | Operator::RefFunc { .. }
            | Operator::RefIsNull
            | Operator::TableGet { .. }
            | Operator::TableSet { .. }
            | Operator::TableSize { .. }
            | Operator::TableGrow { .. }
            | Operator::TableFill { .. } => {
                return Err(unsupported(
                    Feature::ReferenceTypes,
                    format!("reference/table instruction {op:?}"),
                ));
            }

            // constants
            Operator::I32Const { value } => {
                self.push_pending(I32, Expr::I32Const(value as u32), Effects::default(), 1)
            }
            Operator::I64Const { value } => {
                self.push_pending(I64, Expr::I64Const(value as u64), Effects::default(), 1)
            }
            Operator::F32Const { value } => {
                self.push_pending(F32, Expr::F32Const(value.bits()), Effects::default(), 1)
            }
            Operator::F64Const { value } => {
                self.push_pending(F64, Expr::F64Const(value.bits()), Effects::default(), 1)
            }

            // i32 unary/binary
            Operator::I32Eqz => self.un(UnOp::I32Eqz, I32),
            Operator::I32Clz => self.un(UnOp::I32Clz, I32),
            Operator::I32Ctz => self.un(UnOp::I32Ctz, I32),
            Operator::I32Popcnt => self.un(UnOp::I32Popcnt, I32),
            Operator::I32Add => self.bin(BinOp::I32Add, I32),
            Operator::I32Sub => self.bin(BinOp::I32Sub, I32),
            Operator::I32Mul => self.bin(BinOp::I32Mul, I32),
            Operator::I32DivS => self.bin(BinOp::I32DivS, I32),
            Operator::I32DivU => self.bin(BinOp::I32DivU, I32),
            Operator::I32RemS => self.bin(BinOp::I32RemS, I32),
            Operator::I32RemU => self.bin(BinOp::I32RemU, I32),
            Operator::I32And => self.bin(BinOp::I32And, I32),
            Operator::I32Or => self.bin(BinOp::I32Or, I32),
            Operator::I32Xor => self.bin(BinOp::I32Xor, I32),
            Operator::I32Shl => self.bin(BinOp::I32Shl, I32),
            Operator::I32ShrS => self.bin(BinOp::I32ShrS, I32),
            Operator::I32ShrU => self.bin(BinOp::I32ShrU, I32),
            Operator::I32Rotl => self.bin(BinOp::I32Rotl, I32),
            Operator::I32Rotr => self.bin(BinOp::I32Rotr, I32),
            Operator::I32Eq => self.bin(BinOp::I32Eq, I32),
            Operator::I32Ne => self.bin(BinOp::I32Ne, I32),
            Operator::I32LtS => self.bin(BinOp::I32LtS, I32),
            Operator::I32LtU => self.bin(BinOp::I32LtU, I32),
            Operator::I32GtS => self.bin(BinOp::I32GtS, I32),
            Operator::I32GtU => self.bin(BinOp::I32GtU, I32),
            Operator::I32LeS => self.bin(BinOp::I32LeS, I32),
            Operator::I32LeU => self.bin(BinOp::I32LeU, I32),
            Operator::I32GeS => self.bin(BinOp::I32GeS, I32),
            Operator::I32GeU => self.bin(BinOp::I32GeU, I32),

            // i64 unary/binary
            Operator::I64Eqz => self.un(UnOp::I64Eqz, I32),
            Operator::I64Clz => self.un(UnOp::I64Clz, I64),
            Operator::I64Ctz => self.un(UnOp::I64Ctz, I64),
            Operator::I64Popcnt => self.un(UnOp::I64Popcnt, I64),
            Operator::I64Add => self.bin(BinOp::I64Add, I64),
            Operator::I64Sub => self.bin(BinOp::I64Sub, I64),
            Operator::I64Mul => self.bin(BinOp::I64Mul, I64),
            Operator::I64DivS => self.bin(BinOp::I64DivS, I64),
            Operator::I64DivU => self.bin(BinOp::I64DivU, I64),
            Operator::I64RemS => self.bin(BinOp::I64RemS, I64),
            Operator::I64RemU => self.bin(BinOp::I64RemU, I64),
            Operator::I64And => self.bin(BinOp::I64And, I64),
            Operator::I64Or => self.bin(BinOp::I64Or, I64),
            Operator::I64Xor => self.bin(BinOp::I64Xor, I64),
            Operator::I64Shl => self.bin(BinOp::I64Shl, I64),
            Operator::I64ShrS => self.bin(BinOp::I64ShrS, I64),
            Operator::I64ShrU => self.bin(BinOp::I64ShrU, I64),
            Operator::I64Rotl => self.bin(BinOp::I64Rotl, I64),
            Operator::I64Rotr => self.bin(BinOp::I64Rotr, I64),
            Operator::I64Eq => self.bin(BinOp::I64Eq, I32),
            Operator::I64Ne => self.bin(BinOp::I64Ne, I32),
            Operator::I64LtS => self.bin(BinOp::I64LtS, I32),
            Operator::I64LtU => self.bin(BinOp::I64LtU, I32),
            Operator::I64GtS => self.bin(BinOp::I64GtS, I32),
            Operator::I64GtU => self.bin(BinOp::I64GtU, I32),
            Operator::I64LeS => self.bin(BinOp::I64LeS, I32),
            Operator::I64LeU => self.bin(BinOp::I64LeU, I32),
            Operator::I64GeS => self.bin(BinOp::I64GeS, I32),
            Operator::I64GeU => self.bin(BinOp::I64GeU, I32),

            // f32
            Operator::F32Abs => self.un(UnOp::F32Abs, F32),
            Operator::F32Neg => self.un(UnOp::F32Neg, F32),
            Operator::F32Ceil => self.un(UnOp::F32Ceil, F32),
            Operator::F32Floor => self.un(UnOp::F32Floor, F32),
            Operator::F32Trunc => self.un(UnOp::F32Trunc, F32),
            Operator::F32Nearest => self.un(UnOp::F32Nearest, F32),
            Operator::F32Sqrt => self.un(UnOp::F32Sqrt, F32),
            Operator::F32Add => self.bin(BinOp::F32Add, F32),
            Operator::F32Sub => self.bin(BinOp::F32Sub, F32),
            Operator::F32Mul => self.bin(BinOp::F32Mul, F32),
            Operator::F32Div => self.bin(BinOp::F32Div, F32),
            Operator::F32Min => self.bin(BinOp::F32Min, F32),
            Operator::F32Max => self.bin(BinOp::F32Max, F32),
            Operator::F32Copysign => self.bin(BinOp::F32Copysign, F32),
            Operator::F32Eq => self.bin(BinOp::F32Eq, I32),
            Operator::F32Ne => self.bin(BinOp::F32Ne, I32),
            Operator::F32Lt => self.bin(BinOp::F32Lt, I32),
            Operator::F32Gt => self.bin(BinOp::F32Gt, I32),
            Operator::F32Le => self.bin(BinOp::F32Le, I32),
            Operator::F32Ge => self.bin(BinOp::F32Ge, I32),

            // f64
            Operator::F64Abs => self.un(UnOp::F64Abs, F64),
            Operator::F64Neg => self.un(UnOp::F64Neg, F64),
            Operator::F64Ceil => self.un(UnOp::F64Ceil, F64),
            Operator::F64Floor => self.un(UnOp::F64Floor, F64),
            Operator::F64Trunc => self.un(UnOp::F64Trunc, F64),
            Operator::F64Nearest => self.un(UnOp::F64Nearest, F64),
            Operator::F64Sqrt => self.un(UnOp::F64Sqrt, F64),
            Operator::F64Add => self.bin(BinOp::F64Add, F64),
            Operator::F64Sub => self.bin(BinOp::F64Sub, F64),
            Operator::F64Mul => self.bin(BinOp::F64Mul, F64),
            Operator::F64Div => self.bin(BinOp::F64Div, F64),
            Operator::F64Min => self.bin(BinOp::F64Min, F64),
            Operator::F64Max => self.bin(BinOp::F64Max, F64),
            Operator::F64Copysign => self.bin(BinOp::F64Copysign, F64),
            Operator::F64Eq => self.bin(BinOp::F64Eq, I32),
            Operator::F64Ne => self.bin(BinOp::F64Ne, I32),
            Operator::F64Lt => self.bin(BinOp::F64Lt, I32),
            Operator::F64Gt => self.bin(BinOp::F64Gt, I32),
            Operator::F64Le => self.bin(BinOp::F64Le, I32),
            Operator::F64Ge => self.bin(BinOp::F64Ge, I32),

            // conversions
            Operator::I32WrapI64 => self.un(UnOp::I32WrapI64, I32),
            Operator::I32TruncF32S => self.un(UnOp::I32TruncF32S, I32),
            Operator::I32TruncF32U => self.un(UnOp::I32TruncF32U, I32),
            Operator::I32TruncF64S => self.un(UnOp::I32TruncF64S, I32),
            Operator::I32TruncF64U => self.un(UnOp::I32TruncF64U, I32),
            Operator::I64ExtendI32S => self.un(UnOp::I64ExtendI32S, I64),
            Operator::I64ExtendI32U => self.un(UnOp::I64ExtendI32U, I64),
            Operator::I64TruncF32S => self.un(UnOp::I64TruncF32S, I64),
            Operator::I64TruncF32U => self.un(UnOp::I64TruncF32U, I64),
            Operator::I64TruncF64S => self.un(UnOp::I64TruncF64S, I64),
            Operator::I64TruncF64U => self.un(UnOp::I64TruncF64U, I64),
            Operator::F32ConvertI32S => self.un(UnOp::F32ConvertI32S, F32),
            Operator::F32ConvertI32U => self.un(UnOp::F32ConvertI32U, F32),
            Operator::F32ConvertI64S => self.un(UnOp::F32ConvertI64S, F32),
            Operator::F32ConvertI64U => self.un(UnOp::F32ConvertI64U, F32),
            Operator::F32DemoteF64 => self.un(UnOp::F32DemoteF64, F32),
            Operator::F64ConvertI32S => self.un(UnOp::F64ConvertI32S, F64),
            Operator::F64ConvertI32U => self.un(UnOp::F64ConvertI32U, F64),
            Operator::F64ConvertI64S => self.un(UnOp::F64ConvertI64S, F64),
            Operator::F64ConvertI64U => self.un(UnOp::F64ConvertI64U, F64),
            Operator::F64PromoteF32 => self.un(UnOp::F64PromoteF32, F64),
            Operator::I32ReinterpretF32 => self.un(UnOp::I32ReinterpretF32, I32),
            Operator::I64ReinterpretF64 => self.un(UnOp::I64ReinterpretF64, I64),
            Operator::F32ReinterpretI32 => self.un(UnOp::F32ReinterpretI32, F32),
            Operator::F64ReinterpretI64 => self.un(UnOp::F64ReinterpretI64, F64),
            Operator::I32Extend8S => self.un(UnOp::I32Extend8S, I32),
            Operator::I32Extend16S => self.un(UnOp::I32Extend16S, I32),
            Operator::I64Extend8S => self.un(UnOp::I64Extend8S, I64),
            Operator::I64Extend16S => self.un(UnOp::I64Extend16S, I64),
            Operator::I64Extend32S => self.un(UnOp::I64Extend32S, I64),
            Operator::I32TruncSatF32S => self.un(UnOp::I32TruncSatF32S, I32),
            Operator::I32TruncSatF32U => self.un(UnOp::I32TruncSatF32U, I32),
            Operator::I32TruncSatF64S => self.un(UnOp::I32TruncSatF64S, I32),
            Operator::I32TruncSatF64U => self.un(UnOp::I32TruncSatF64U, I32),
            Operator::I64TruncSatF32S => self.un(UnOp::I64TruncSatF32S, I64),
            Operator::I64TruncSatF32U => self.un(UnOp::I64TruncSatF32U, I64),
            Operator::I64TruncSatF64S => self.un(UnOp::I64TruncSatF64S, I64),
            Operator::I64TruncSatF64U => self.un(UnOp::I64TruncSatF64U, I64),

            op => {
                let name = format!("{op:?}");
                let name = name
                    .split_whitespace()
                    .next()
                    .unwrap_or(&name)
                    .trim_end_matches('{');
                return Err(match classify_op(name) {
                    Some(feature) => unsupported(feature, format!("instruction {name}")),
                    None => anyhow::anyhow!("unsupported instruction: {op:?}"),
                });
            }
        }
        Ok(())
    }
}

/// Binary operators that may trap (divide/remainder by zero or overflow).
fn bin_traps(op: BinOp) -> bool {
    use BinOp::*;
    matches!(
        op,
        I32DivS | I32DivU | I32RemS | I32RemU | I64DivS | I64DivU | I64RemS | I64RemU
    )
}

/// Unary operators that may trap: the non-saturating float-to-integer truncations.
/// The saturating `*_sat_*` forms do not trap.
fn un_traps(op: UnOp) -> bool {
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
    )
}

/// Attribute an untranslated operator to a feature.
/// Operators controlled by `Validator` features never reach this point.
/// What does reach it are the families our base validation accepts.
/// An unclassified operator here is a dewasm bug, and the specification harness treats it as such.
fn classify_op(name: &str) -> Option<Feature> {
    let starts = |prefixes: &[&str]| prefixes.iter().any(|p| name.starts_with(p));
    if starts(&[
        "CallRef",
        "ReturnCallRef",
        "BrOnNull",
        "BrOnNonNull",
        "RefAsNonNull",
    ]) {
        Some(Feature::FunctionReferences)
    } else if starts(&[
        "RefEq",
        "RefTest",
        "RefCast",
        "RefI31",
        "I31Get",
        "StructNew",
        "StructGet",
        "StructSet",
        "ArrayNew",
        "ArrayGet",
        "ArraySet",
        "ArrayLen",
        "ArrayFill",
        "ArrayCopy",
        "ArrayInit",
        "AnyConvert",
        "ExternConvert",
        "BrOnCast",
    ]) {
        Some(Feature::Gc)
    } else if starts(&["Try", "Catch", "Delegate", "Rethrow", "Throw"]) {
        // The retired `try`/`catch`/`rethrow`/`delegate` encoding is refused at validation.
        // `LEGACY_EXCEPTIONS` is off.
        // So this only attributes a form that reaches the builder some other way.
        Some(Feature::ExceptionHandling)
    } else if name.contains("Atomic") {
        Some(Feature::Threads)
    } else if name.contains("128") || name.contains("MulWide") {
        Some(Feature::WideArithmetic)
    } else {
        None
    }
}
