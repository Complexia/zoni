//! The reference interpreter for Zoni Core.
//!
//! This is the executable definition of Core semantics. It is written for
//! clarity, not speed: every operation is evaluated exactly as `docs/SPEC.md`
//! describes, every trap is reported with its location, and allocations are
//! counted so that resource contracts can be tested dynamically.

use std::cell::RefCell;
use std::rc::Rc;
use zoni_core::ir::*;
use zoni_core::{IntTy, Span, Ty};

pub mod js;

/// Memory that slices refer to. Cloning a `Buf` gives another reference to
/// the same memory: a `JsStore` through one slice is seen by every slice of
/// the buffer. `fresh_copies` copies the memory itself.
#[derive(Clone, Debug)]
pub struct Buf(Rc<RefCell<Vec<Value>>>);

impl Buf {
    pub fn new(v: Vec<Value>) -> Buf {
        Buf(Rc::new(RefCell::new(v)))
    }
    pub fn len(&self) -> usize {
        self.0.borrow().len()
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub fn get(&self, i: usize) -> Value {
        self.0.borrow()[i].clone()
    }
    /// Whether both refer to the same memory.
    pub fn is(&self, o: &Buf) -> bool {
        Rc::ptr_eq(&self.0, &o.0)
    }
    fn set(&self, i: usize, v: Value) {
        self.0.borrow_mut()[i] = v;
    }
    /// A copy of the elements `[start, start + len)`.
    pub fn range(&self, start: usize, len: usize) -> Vec<Value> {
        self.0.borrow()[start..start + len].to_vec()
    }
}

/// `args` with their memory copied, keeping which slices share it: what a
/// run may write to without the caller's values changing.
pub fn fresh_copies(args: &[Value]) -> Vec<Value> {
    fn go(v: &Value, seen: &mut Vec<(*const RefCell<Vec<Value>>, Buf)>) -> Value {
        let mut buf = |b: &Buf| {
            let at = Rc::as_ptr(&b.0);
            if let Some((_, c)) = seen.iter().find(|(p, _)| *p == at) {
                return c.clone();
            }
            let c = Buf::new(b.0.borrow().clone());
            seen.push((at, c.clone()));
            c
        };
        match v {
            Value::Slice(b, s, l) => Value::Slice(buf(b), *s, *l),
            Value::Vec(b) => Value::Vec(buf(b)),
            Value::Opt(Some(x)) => Value::Opt(Some(Box::new(go(x, seen)))),
            Value::Struct(fs) => Value::Struct(Rc::new(fs.iter().map(|x| go(x, seen)).collect())),
            _ => v.clone(),
        }
    }
    let mut seen = vec![];
    args.iter().map(|v| go(v, &mut seen)).collect()
}

#[derive(Clone, Debug)]
pub enum Value {
    Unit,
    Bool(bool),
    Int(i128),
    F64(f64),
    /// A view `[start, start + len)` into a shared buffer.
    Slice(Buf, usize, usize),
    Vec(Buf),
    Opt(Option<Box<Value>>),
    Struct(Rc<Vec<Value>>),
}

impl Value {
    pub fn bytes(b: &[u8]) -> Value {
        let v: Vec<Value> = b.iter().map(|&x| Value::Int(x as i128)).collect();
        let n = v.len();
        Value::Slice(Buf::new(v), 0, n)
    }
    pub fn as_int(&self) -> i128 {
        match self {
            Value::Int(v) => *v,
            _ => panic!("expected an integer value, found {self:?}"),
        }
    }
    pub fn as_f64(&self) -> f64 {
        match self {
            Value::F64(v) => *v,
            _ => panic!("expected an f64 value, found {self:?}"),
        }
    }
    pub fn as_bool(&self) -> bool {
        match self {
            Value::Bool(b) => *b,
            _ => panic!("expected a bool value, found {self:?}"),
        }
    }
    fn slice_parts(&self) -> (&Buf, usize, usize) {
        match self {
            Value::Slice(b, s, l) => (b, *s, *l),
            _ => panic!("expected a slice value, found {self:?}"),
        }
    }
    /// Structural equality where floats compare by bit pattern (so NaN equals
    /// NaN and -0 differs from +0). Used by differential tests.
    pub fn same(&self, other: &Value) -> bool {
        match (self, other) {
            (Value::Unit, Value::Unit) => true,
            (Value::Bool(a), Value::Bool(b)) => a == b,
            (Value::Int(a), Value::Int(b)) => a == b,
            (Value::F64(a), Value::F64(b)) => a.to_bits() == b.to_bits() || (a.is_nan() && b.is_nan()),
            (Value::Opt(a), Value::Opt(b)) => match (a, b) {
                (None, None) => true,
                (Some(a), Some(b)) => a.same(b),
                _ => false,
            },
            (Value::Slice(..), Value::Slice(..)) | (Value::Vec(_), Value::Vec(_)) => {
                let a = self.elements();
                let b = other.elements();
                a.len() == b.len() && a.iter().zip(&b).all(|(x, y)| x.same(y))
            }
            (Value::Struct(a), Value::Struct(b)) => a.len() == b.len() && a.iter().zip(b.iter()).all(|(x, y)| x.same(y)),
            _ => false,
        }
    }
    /// A copy of the elements a slice or vector has now.
    pub fn elements(&self) -> Vec<Value> {
        match self {
            Value::Slice(b, s, l) => b.range(*s, *l),
            Value::Vec(b) => b.range(0, b.len()),
            _ => vec![],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrapKind {
    Overflow,
    DivisionByZero,
    OutOfBounds,
    ShiftOverflow,
    UnwrapNone,
    CastOutOfRange,
    StackExhausted,
    FuelExhausted,
    /// A `requires` clause was false on entry (contract checking only).
    RequiresViolated,
    /// An `ensures` clause was false on return (contract checking only).
    EnsuresViolated,
    /// Contract arithmetic went past 128 bits, so the clause is undecided
    /// here (contract checking only).
    ContractTooLarge,
    /// A loop invariant was false on entry to the loop (contract checking only).
    InvariantEntryViolated,
    /// A loop invariant was false at the loop head after an iteration
    /// (contract checking only).
    InvariantViolated,
    /// A termination measure (`decreases`) did not get smaller, or was
    /// negative, at a loop's back edge or a recursive call (contract
    /// checking only).
    DecreasesViolated,
}

impl TrapKind {
    pub fn describe(self) -> &'static str {
        match self {
            TrapKind::Overflow => "arithmetic overflow",
            TrapKind::DivisionByZero => "division by zero",
            TrapKind::OutOfBounds => "index out of bounds",
            TrapKind::ShiftOverflow => "shift amount too large",
            TrapKind::UnwrapNone => "unwrap of None",
            TrapKind::CastOutOfRange => "value does not fit the target type",
            TrapKind::StackExhausted => "call depth limit exceeded",
            TrapKind::FuelExhausted => "step limit exceeded",
            TrapKind::RequiresViolated => "precondition violated",
            TrapKind::EnsuresViolated => "postcondition violated",
            TrapKind::ContractTooLarge => "contract arithmetic beyond 128 bits (not checked)",
            TrapKind::InvariantEntryViolated => "loop invariant false on entry",
            TrapKind::InvariantViolated => "loop invariant not preserved",
            TrapKind::DecreasesViolated => "termination measure did not decrease",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Trap {
    pub kind: TrapKind,
    pub span: Span,
    pub function: String,
}

#[derive(Clone, Debug, Default)]
pub struct Stats {
    /// The most recently executed `return`: after a call, the one that
    /// ended the outermost function.
    pub last_return: Option<Span>,
    pub steps: u64,
    pub allocations: u64,
    pub allocated_elements: u64,
    pub max_depth: u32,
}

pub struct Interpreter<'m> {
    pub module: &'m Module,
    pub fuel: u64,
    pub max_depth: u32,
    pub stats: Stats,
    /// Evaluate `requires` on entry and `ensures` on return.
    pub check_contracts: bool,
    depth: u32,
    /// Contract clauses use mathematical integers.
    math: bool,
    /// The call graph's components (`zoni_core::ir::call_sccs`), computed
    /// when contracts are checked.
    sccs: Option<Vec<usize>>,
    /// Some function writes memory (`zoni_core::ir::stores`), computed when
    /// contracts are checked.
    writes: Option<bool>,
    /// Above zero while a contract clause or a termination measure is
    /// evaluated, including in the functions it calls (the prover's
    /// `contract_depth`). A call there is not a call of the program, so it
    /// checks no measure: neither a recursive call's nor a loop's. Checking
    /// one would evaluate measures inside measures, without end when a
    /// measure calls a function of its own cycle (journal E32 review).
    clause_depth: u32,
}

/// Running out of steps or call depth: not a property of the clause being
/// evaluated, so never read as its value or skipped as ill-defined.
fn exhausted(t: &Trap) -> bool {
    matches!(t.kind, TrapKind::FuelExhausted | TrapKind::StackExhausted)
}

enum Flow {
    Normal,
    Break,
    Continue,
    Return(Value),
}

type R<T> = Result<T, Trap>;

impl<'m> Interpreter<'m> {
    pub fn new(module: &'m Module) -> Self {
        Interpreter {
            module,
            fuel: 1_000_000_000,
            max_depth: zoni_core::MAX_CALL_DEPTH,
            stats: Stats::default(),
            check_contracts: false,
            depth: 0,
            math: false,
            sccs: None,
            writes: None,
            clause_depth: 0,
        }
    }

    pub fn call_by_name(&mut self, name: &str, args: Vec<Value>) -> R<Value> {
        let (fid, _) = self.module.function(name).unwrap_or_else(|| panic!("no function named `{name}`"));
        self.call(fid, args, Span::DUMMY)
    }

    pub fn call(&mut self, fid: FnId, args: Vec<Value>, span: Span) -> R<Value> {
        self.call_full(fid, args, span).map(|(v, _)| v)
    }

    /// Call a function; also return the final values of its parameters, which
    /// in-out parameters write back to the caller.
    pub fn call_full(&mut self, fid: FnId, args: Vec<Value>, span: Span) -> R<(Value, Vec<Value>)> {
        let f = &self.module.functions[fid as usize];
        if self.depth >= self.max_depth {
            return Err(Trap { kind: TrapKind::StackExhausted, span, function: f.name.clone() });
        }
        // The depth counts the callee's contract clauses too: an `ensures`
        // that calls its own function nests without end otherwise, below
        // the limit, until the native stack overflows.
        self.depth += 1;
        self.stats.max_depth = self.stats.max_depth.max(self.depth);
        let r = self.call_frame(fid, args);
        self.depth -= 1;
        r
    }

    fn call_frame(&mut self, fid: FnId, args: Vec<Value>) -> R<(Value, Vec<Value>)> {
        let f = &self.module.functions[fid as usize];
        let mut frame = Frame { f, locals: vec![None; f.locals.len()], result: None, old: vec![], entry: vec![] };
        for (&p, a) in f.params.iter().zip(args) {
            frame.locals[p as usize] = Some(a);
        }
        if self.check_contracts {
            frame.old = frame.locals.clone();
            // The measure at entry reads memory as it was then. (Clauses do
            // not: an `ensures` runs when the function returns, and reads
            // the bytes there are then.)
            if !f.contract.decreases.is_empty() {
                let params: Vec<Value> = f.params.iter().map(|&p| frame.locals[p as usize].clone().expect("bound parameter")).collect();
                frame.entry = vec![None; f.locals.len()];
                let writes = *self.writes.get_or_insert_with(|| zoni_core::ir::stores(self.module).contains(&true));
                let params = if writes { fresh_copies(&params) } else { params };
                for (&p, v) in f.params.iter().zip(params) {
                    frame.entry[p as usize] = Some(v);
                }
            }
            for r in &f.contract.requires {
                if !self.contract_clause(&mut frame, r)? {
                    return Err(Trap { kind: TrapKind::RequiresViolated, span: r.span, function: f.name.clone() });
                }
            }
        }
        // A callee runs with machine arithmetic even when a contract clause
        // calls it, as the prover inlines it (journal E29).
        let was = std::mem::replace(&mut self.math, false);
        let flow = self.block(&mut frame, &f.body);
        self.math = was;
        let v = match flow? {
            Flow::Return(v) => v,
            _ => Value::Unit,
        };
        if self.check_contracts && !f.contract.ensures.is_empty() {
            frame.result = Some(v.clone());
            for e in &f.contract.ensures {
                if !self.contract_clause(&mut frame, e)? {
                    return Err(Trap { kind: TrapKind::EnsuresViolated, span: e.span, function: f.name.clone() });
                }
            }
        }
        let finals = f.params.iter().map(|&p| frame.locals[p as usize].clone().unwrap_or(Value::Unit)).collect();
        Ok((v, finals))
    }

    /// A termination measure: each clause as a mathematical integer, or a
    /// `number` clause as its IEEE value, or `Ok(None)` where evaluating it
    /// fails. A measure needs no well-definedness (the prover reads it
    /// totally), so such a point is not checked rather than reported as a
    /// failure. A `number` that is NaN, infinite or fractional is a value,
    /// not a failure: `measure_decreases` rejects it. Running out of steps
    /// or call depth is neither: it is the run's trap, with its own reason.
    fn measure(&mut self, frame: &mut Frame, dec: &[Expr]) -> R<Option<Vec<zoni_core::ir::MeasureValue>>> {
        let was = self.math;
        self.math = true;
        self.clause_depth += 1;
        let mut out = Some(vec![]);
        for d in dec {
            match self.expr(frame, d) {
                Ok(Value::F64(v)) => out.as_mut().map(|o| o.push(zoni_core::ir::MeasureValue::F64(v))),
                Ok(v) => out.as_mut().map(|o| o.push(zoni_core::ir::MeasureValue::Int(v.as_int()))),
                Err(t) if exhausted(&t) => {
                    self.math = was;
                    self.clause_depth -= 1;
                    return Err(t);
                }
                Err(_) => {
                    out = None;
                    break;
                }
            };
        }
        self.math = was;
        self.clause_depth -= 1;
        Ok(out)
    }

    /// A recursive call must make the callee's measure, on its arguments,
    /// smaller than the caller's on entry, which must not be negative.
    fn check_recursive_call(&mut self, frame: &Frame, fid: FnId, args: &[Value], span: Span) -> R<()> {
        let callee = &self.module.functions[fid as usize];
        let caller = frame.f;
        if callee.contract.decreases.is_empty() || caller.contract.decreases.is_empty() {
            return Ok(());
        }
        let sccs = self.sccs.get_or_insert_with(|| zoni_core::ir::call_sccs(self.module).0);
        let me = self.module.functions.iter().position(|g| std::ptr::eq(g, caller)).expect("caller in module");
        if sccs[me] != sccs[fid as usize] {
            return Ok(());
        }
        let mut at_entry = Frame { f: caller, locals: frame.entry.clone(), result: None, old: frame.entry.clone(), entry: vec![] };
        let Some(before) = self.measure(&mut at_entry, &caller.contract.decreases)? else { return Ok(()) };
        let mut locals = vec![None; callee.locals.len()];
        for (&p, a) in callee.params.iter().zip(args) {
            locals[p as usize] = Some(a.clone());
        }
        let mut cf = Frame { f: callee, old: locals.clone(), locals, result: None, entry: vec![] };
        // A call outside the callee's `requires` is reported as that.
        for r in &callee.contract.requires {
            match self.contract_clause(&mut cf, r) {
                Ok(true) => {}
                Err(t) if exhausted(&t) => return Err(t),
                _ => return Ok(()),
            }
        }
        let Some(after) = self.measure(&mut cf, &callee.contract.decreases)? else { return Ok(()) };
        if !zoni_core::ir::measure_decreases(&before, &after) {
            return Err(Trap { kind: TrapKind::DecreasesViolated, span, function: caller.name.clone() });
        }
        Ok(())
    }

    fn contract_clause(&mut self, frame: &mut Frame, e: &Expr) -> R<bool> {
        let was = self.math;
        self.math = true;
        self.clause_depth += 1;
        let r = self.expr(frame, e);
        self.clause_depth -= 1;
        self.math = was;
        Ok(r?.as_bool())
    }

    fn tick(&mut self, frame: &Frame, span: Span) -> R<()> {
        self.stats.steps += 1;
        if self.stats.steps > self.fuel {
            return Err(Trap { kind: TrapKind::FuelExhausted, span, function: frame.f.name.clone() });
        }
        Ok(())
    }

    fn block(&mut self, frame: &mut Frame, b: &Block) -> R<Flow> {
        for s in b {
            match self.stmt(frame, s)? {
                Flow::Normal => {}
                other => return Ok(other),
            }
        }
        Ok(Flow::Normal)
    }

    fn stmt(&mut self, frame: &mut Frame, s: &Stmt) -> R<Flow> {
        self.tick(frame, s.span)?;
        match &s.kind {
            StmtKind::Let { var, init } | StmtKind::Assign { var, value: init } => {
                let v = self.expr(frame, init)?;
                frame.locals[*var as usize] = Some(v);
                Ok(Flow::Normal)
            }
            StmtKind::AssignField { var, path, value } => {
                let v = self.expr(frame, value)?;
                let slot = frame.locals[*var as usize].as_mut().expect("unbound local");
                set_path(slot, path, v);
                Ok(Flow::Normal)
            }
            StmtKind::JsStore { slice, index, value } => {
                let s = self.expr(frame, slice)?;
                let i = self.expr(frame, index)?;
                let v = self.expr(frame, value)?;
                let (buf, start, len) = s.slice_parts();
                let at = match i {
                    Value::F64(x) => js::integer_index(x, len),
                    i => usize::try_from(i.as_int()).ok().filter(|&k| k < len),
                };
                if let Some(k) = at {
                    buf.set(start + k, v);
                }
                Ok(Flow::Normal)
            }
            StmtKind::If { cond, then_, else_ } => {
                if self.expr(frame, cond)?.as_bool() {
                    self.block(frame, then_)
                } else {
                    self.block(frame, else_)
                }
            }
            StmtKind::While { cond, body, step, inv, dec } => {
                let mut entry = true;
                // Measures are checked only under `--contracts`, and only for
                // the program's own loops, not in a function a clause calls.
                let measured = self.check_contracts && self.clause_depth == 0 && !dec.is_empty();
                loop {
                    self.tick(frame, s.span)?;
                    if self.check_contracts {
                        for i in inv {
                            if !self.contract_clause(frame, i)? {
                                let kind = if entry { TrapKind::InvariantEntryViolated } else { TrapKind::InvariantViolated };
                                return Err(Trap { kind, span: i.span, function: frame.f.name.clone() });
                            }
                        }
                    }
                    entry = false;
                    // The measure before the condition runs (its side
                    // effects are part of the iteration).
                    let before = if measured { self.measure(frame, dec)? } else { None };
                    if !self.expr(frame, cond)?.as_bool() {
                        break;
                    }
                    match self.block(frame, body)? {
                        Flow::Break => break,
                        Flow::Return(v) => return Ok(Flow::Return(v)),
                        Flow::Normal | Flow::Continue => {}
                    }
                    match self.block(frame, step)? {
                        Flow::Return(v) => return Ok(Flow::Return(v)),
                        Flow::Break => break,
                        _ => {}
                    }
                    // The back edge: the measure got smaller. Evaluated only
                    // when it was before: a measure never runs otherwise.
                    if let Some(b) = &before {
                        if let Some(a) = self.measure(frame, dec)? {
                            if !zoni_core::ir::measure_decreases(b, &a) {
                                return Err(Trap { kind: TrapKind::DecreasesViolated, span: dec[0].span, function: frame.f.name.clone() });
                            }
                        }
                    }
                }
                Ok(Flow::Normal)
            }
            StmtKind::Break => Ok(Flow::Break),
            StmtKind::Continue => Ok(Flow::Continue),
            StmtKind::Return(e) => {
                let v = match e {
                    Some(e) => self.expr(frame, e)?,
                    None => Value::Unit,
                };
                self.stats.last_return = Some(s.span);
                Ok(Flow::Return(v))
            }
            StmtKind::Expr(e) => {
                self.expr(frame, e)?;
                Ok(Flow::Normal)
            }
        }
    }

    fn trap<T>(&self, frame: &Frame, kind: TrapKind, span: Span) -> R<T> {
        Err(Trap { kind, span, function: frame.f.name.clone() })
    }

    fn int_result(&self, frame: &Frame, t: IntTy, v: Option<i128>, span: Span) -> R<Value> {
        if self.math {
            return match v {
                Some(v) => Ok(Value::Int(v)),
                // Contract arithmetic is mathematical; past 128 bits this
                // interpreter cannot decide the clause (it is not a trap).
                None => self.trap(frame, TrapKind::ContractTooLarge, span),
            };
        }
        match v {
            Some(v) if t.contains(v) => Ok(Value::Int(v)),
            _ => self.trap(frame, TrapKind::Overflow, span),
        }
    }

    fn expr(&mut self, frame: &mut Frame, e: &Expr) -> R<Value> {
        match &e.kind {
            ExprKind::Lit(l) => Ok(match l {
                Lit::Unit => Value::Unit,
                Lit::Bool(b) => Value::Bool(*b),
                Lit::Int(v) => Value::Int(*v),
                Lit::F64(v) => Value::F64(*v),
            }),
            ExprKind::Var(v) => Ok(frame.locals[*v as usize].clone().expect("unbound local")),
            ExprKind::Unary(op, a) => {
                let x = self.expr(frame, a)?;
                match (op, &a.ty) {
                    (UnOp::Neg, Ty::F64) => Ok(Value::F64(-x.as_f64())),
                    (UnOp::Neg, Ty::Int(t)) => self.int_result(frame, *t, x.as_int().checked_neg(), e.span),
                    (UnOp::Not, _) => Ok(Value::Bool(!x.as_bool())),
                    (UnOp::BitNot, Ty::Int(t)) => Ok(Value::Int(t.wrap(!x.as_int()))),
                    _ => unreachable!("ill-typed unary"),
                }
            }
            ExprKind::Binary(op, a, b) => {
                if op.is_logic() {
                    let l = self.expr(frame, a)?.as_bool();
                    let short = match op {
                        BinOp::And => !l,
                        _ => l,
                    };
                    if short {
                        return Ok(Value::Bool(l));
                    }
                    return Ok(Value::Bool(self.expr(frame, b)?.as_bool()));
                }
                let l = self.expr(frame, a)?;
                let r = self.expr(frame, b)?;
                self.binary(frame, *op, &a.ty, l, r, e.span)
            }
            ExprKind::Cond(c, a, b) => {
                if self.expr(frame, c)?.as_bool() {
                    self.expr(frame, a)
                } else {
                    self.expr(frame, b)
                }
            }
            ExprKind::Call(fid, args) => {
                let mut vals = Vec::with_capacity(args.len());
                for a in args {
                    vals.push(self.expr(frame, a)?);
                }
                let callee = &self.module.functions[*fid as usize];
                if self.check_contracts && self.clause_depth == 0 {
                    self.check_recursive_call(frame, *fid, &vals, e.span)?;
                }
                let (v, finals) = self.call_full(*fid, vals, e.span)?;
                for (i, a) in args.iter().enumerate() {
                    if callee.mode(i) == ParamMode::InOut {
                        if let Some((var, path)) = zoni_core::check::place_of(a) {
                            let slot = frame.locals[var as usize].as_mut().expect("unbound local");
                            set_path(slot, &path, finals[i].clone());
                        }
                    }
                }
                Ok(v)
            }
            ExprKind::Len(a) => {
                let s = self.expr(frame, a)?;
                Ok(Value::Int(s.slice_parts().2 as i128))
            }
            ExprKind::Index(a, i) | ExprKind::Get(a, i) => {
                let s = self.expr(frame, a)?;
                let i = self.expr(frame, i)?.as_int();
                let (buf, start, len) = s.slice_parts();
                let hit = if i >= 0 && (i as u128) < len as u128 { Some(buf.get(start + i as usize)) } else { None };
                match (&e.kind, hit) {
                    (ExprKind::Index(..), Some(v)) => Ok(v),
                    (ExprKind::Index(..), None) => self.trap(frame, TrapKind::OutOfBounds, e.span),
                    (_, h) => Ok(Value::Opt(h.map(Box::new))),
                }
            }
            ExprKind::Cast(a) => {
                let x = self.expr(frame, a)?;
                match (&a.ty, &e.ty) {
                    (Ty::Int(_), Ty::Int(t)) => {
                        let v = x.as_int();
                        if t.contains(v) { Ok(Value::Int(v)) } else { self.trap(frame, TrapKind::CastOutOfRange, e.span) }
                    }
                    (Ty::Int(_), Ty::F64) => Ok(Value::F64(x.as_int() as f64)),
                    (Ty::F64, Ty::Int(t)) => {
                        let v = x.as_f64();
                        if v.is_finite() && v.trunc() == v && v >= t.min_value() as f64 && v <= t.max_value() as f64 {
                            let iv = v as i128;
                            if t.contains(iv) {
                                return Ok(Value::Int(iv));
                            }
                        }
                        self.trap(frame, TrapKind::CastOutOfRange, e.span)
                    }
                    (Ty::F64, Ty::F64) => Ok(x),
                    _ => unreachable!("ill-typed cast"),
                }
            }
            ExprKind::Some(a) => Ok(Value::Opt(Some(Box::new(self.expr(frame, a)?)))),
            ExprKind::None => Ok(Value::Opt(None)),
            ExprKind::Intrinsic(i, args) => {
                let mut vals = Vec::with_capacity(args.len());
                for a in args {
                    vals.push(self.expr(frame, a)?);
                }
                self.intrinsic(frame, *i, args, vals, e)
            }
            ExprKind::StructLit(_, fields) => {
                let mut vals = Vec::with_capacity(fields.len());
                for a in fields {
                    vals.push(self.expr(frame, a)?);
                }
                Ok(Value::Struct(Rc::new(vals)))
            }
            ExprKind::Field(a, idx) => match self.expr(frame, a)? {
                Value::Struct(fs) => Ok(fs[*idx as usize].clone()),
                _ => unreachable!("ill-typed field access"),
            },
            ExprKind::Let(v, init, body) => {
                let x = self.expr(frame, init)?;
                frame.locals[*v as usize] = Some(x);
                self.expr(frame, body)
            }
            ExprKind::Result => Ok(frame.result.clone().expect("`result` outside an ensures clause")),
            ExprKind::Old(v) => Ok(frame.old.get(*v as usize).cloned().flatten().expect("`old` outside a contract")),
        }
    }

    fn binary(&mut self, frame: &Frame, op: BinOp, ty: &Ty, l: Value, r: Value, span: Span) -> R<Value> {
        match ty {
            Ty::F64 => {
                let (a, b) = (l.as_f64(), r.as_f64());
                Ok(match op {
                    BinOp::Add => Value::F64(a + b),
                    BinOp::Sub => Value::F64(a - b),
                    BinOp::Mul => Value::F64(a * b),
                    BinOp::Div => Value::F64(a / b),
                    BinOp::Rem => Value::F64(a % b),
                    BinOp::Eq => Value::Bool(a == b),
                    BinOp::Ne => Value::Bool(a != b),
                    BinOp::Lt => Value::Bool(a < b),
                    BinOp::Le => Value::Bool(a <= b),
                    BinOp::Gt => Value::Bool(a > b),
                    BinOp::Ge => Value::Bool(a >= b),
                    _ => unreachable!("ill-typed f64 op"),
                })
            }
            Ty::Bool => {
                let (a, b) = (l.as_bool(), r.as_bool());
                Ok(Value::Bool(match op {
                    BinOp::Eq => a == b,
                    BinOp::Ne => a != b,
                    _ => unreachable!("ill-typed bool op"),
                }))
            }
            Ty::Int(t) => {
                let t = *t;
                let (a, b) = (l.as_int(), r.as_int());
                match op {
                    BinOp::Add => self.int_result(frame, t, a.checked_add(b), span),
                    BinOp::Sub => self.int_result(frame, t, a.checked_sub(b), span),
                    BinOp::Mul => self.int_result(frame, t, a.checked_mul(b), span),
                    BinOp::Div | BinOp::Rem => {
                        if b == 0 {
                            return self.trap(frame, TrapKind::DivisionByZero, span);
                        }
                        let v = if op == BinOp::Div { a / b } else { a % b };
                        // MIN / -1 overflows; MIN % -1 is also rejected, as in Rust.
                        if t.signed() && a == t.min_value() && b == -1 && !self.math {
                            return self.trap(frame, TrapKind::Overflow, span);
                        }
                        self.int_result(frame, t, Some(v), span)
                    }
                    BinOp::BitAnd => Ok(Value::Int(t.wrap(a & b))),
                    BinOp::BitOr => Ok(Value::Int(t.wrap(a | b))),
                    BinOp::BitXor => Ok(Value::Int(t.wrap(a ^ b))),
                    BinOp::Shl | BinOp::Shr => {
                        if b < 0 || b >= t.bits() as i128 {
                            return self.trap(frame, TrapKind::ShiftOverflow, span);
                        }
                        let v = if op == BinOp::Shl { t.wrap(a << b) } else { a >> b };
                        Ok(Value::Int(v))
                    }
                    BinOp::Eq => Ok(Value::Bool(a == b)),
                    BinOp::Ne => Ok(Value::Bool(a != b)),
                    BinOp::Lt => Ok(Value::Bool(a < b)),
                    BinOp::Le => Ok(Value::Bool(a <= b)),
                    BinOp::Gt => Ok(Value::Bool(a > b)),
                    BinOp::Ge => Ok(Value::Bool(a >= b)),
                    BinOp::And | BinOp::Or => unreachable!(),
                }
            }
            _ => unreachable!("ill-typed binary op on {ty}"),
        }
    }

    fn intrinsic(&mut self, frame: &Frame, i: Intrinsic, args: &[Expr], vals: Vec<Value>, e: &Expr) -> R<Value> {
        use Intrinsic::*;
        let int_ty = |k: usize| args[k].ty.as_int().unwrap();
        Ok(match i {
            JsIndex => {
                let (buf, start, len) = vals[0].slice_parts();
                let idx = vals[1].as_f64();
                match js::integer_index(idx, len) {
                    Some(k) => Value::Opt(Some(Box::new(buf.get(start + k)))),
                    None => Value::Opt(None),
                }
            }
            JsToNumber => match &vals[0] {
                Value::Opt(Some(v)) => Value::F64(v.as_int() as f64),
                Value::Opt(None) => Value::F64(f64::NAN),
                _ => unreachable!(),
            },
            JsToInt32 => Value::Int(js::to_int32(vals[0].as_f64()) as i128),
            JsToUint32 => Value::Int(js::to_uint32(vals[0].as_f64()) as i128),
            JsToUint8 => Value::Int(match &vals[0] {
                // 2^8 divides 2^32, so ToUint8 is ToUint32 modulo 256.
                Value::F64(x) => (js::to_uint32(*x) % 256) as i128,
                x => x.as_int().rem_euclid(256),
            }),
            WrappingAdd => Value::Int(int_ty(0).wrap(vals[0].as_int() + vals[1].as_int())),
            WrappingSub => Value::Int(int_ty(0).wrap(vals[0].as_int() - vals[1].as_int())),
            WrappingMul => {
                let t = int_ty(0);
                // Reduce first so the product cannot overflow i128.
                let m = 1i128 << t.bits();
                let a = vals[0].as_int().rem_euclid(m) as u128;
                let b = vals[1].as_int().rem_euclid(m) as u128;
                Value::Int(t.wrap((a.wrapping_mul(b) & (u128::MAX >> (128 - t.bits()))) as i128))
            }
            WrappingShl | WrappingShr => {
                let t = int_ty(0);
                // `rem_euclid`: in a clause the amount can be negative.
                let amt = vals[1].as_int().rem_euclid(t.bits() as i128);
                let a = vals[0].as_int();
                Value::Int(if i == WrappingShl { t.wrap(a << amt) } else { a >> amt })
            }
            SaturatingAdd | SaturatingSub => {
                let t = int_ty(0);
                let v = if i == SaturatingAdd { vals[0].as_int() + vals[1].as_int() } else { vals[0].as_int() - vals[1].as_int() };
                Value::Int(v.clamp(t.min_value(), t.max_value()))
            }
            IsSome => Value::Bool(matches!(vals[0], Value::Opt(Some(_)))),
            Unwrap => match &vals[0] {
                Value::Opt(Some(v)) => (**v).clone(),
                _ => return self.trap(frame, TrapKind::UnwrapNone, e.span),
            },
            UnwrapOr => match &vals[0] {
                Value::Opt(Some(v)) => (**v).clone(),
                _ => vals[1].clone(),
            },
            SliceToVec => {
                let els = vals[0].elements();
                self.stats.allocations += 1;
                self.stats.allocated_elements += els.len() as u64;
                Value::Vec(Buf::new(els))
            }
            VecAsSlice => match &vals[0] {
                Value::Vec(b) => Value::Slice(b.clone(), 0, b.len()),
                _ => unreachable!(),
            },
            SubSlice => {
                let (buf, start, len) = vals[0].slice_parts();
                let lo = vals[1].as_int();
                let hi = vals[2].as_int();
                if lo < 0 || hi < lo || hi as usize > len {
                    return self.trap(frame, TrapKind::OutOfBounds, e.span);
                }
                Value::Slice(buf.clone(), start + lo as usize, (hi - lo) as usize)
            }
            JsSubarray => {
                let (buf, start, len) = vals[0].slice_parts();
                let (lo, hi) = js::relative_range(vals[1].as_f64(), vals[2].as_f64(), len);
                Value::Slice(buf.clone(), start + lo, hi - lo)
            }
            AsciiLower => {
                let b = vals[0].as_int();
                Value::Int(if (65..=90).contains(&b) { b + 32 } else { b })
            }
            F64Floor => Value::F64(vals[0].as_f64().floor()),
            F64Trunc => Value::F64(vals[0].as_f64().trunc()),
            F64Abs => Value::F64(vals[0].as_f64().abs()),
            F64Min => Value::F64(js::math_min(vals[0].as_f64(), vals[1].as_f64())),
            F64Max => Value::F64(js::math_max(vals[0].as_f64(), vals[1].as_f64())),
        })
    }
}

struct Frame<'m> {
    f: &'m Function,
    locals: Vec<Option<Value>>,
    result: Option<Value>,
    /// Parameter values on entry, for `old(..)` (contract checking only).
    old: Vec<Option<Value>>,
    /// Parameter values on entry with the memory they viewed then, for the
    /// function's own termination measure (contract checking only).
    entry: Vec<Option<Value>>,
}

fn set_path(slot: &mut Value, path: &[u32], v: Value) {
    match path.split_first() {
        None => *slot = v,
        Some((&i, rest)) => match slot {
            Value::Struct(fs) => set_path(&mut Rc::make_mut(fs)[i as usize], rest, v),
            _ => panic!("field assignment on a non-struct value"),
        },
    }
}

/// What a run left in the byte arrays it was given, where that differs from
/// `before`: ` [arg 1 = hex:00ff]` for each, counting from 1. Every engine of
/// `zoni diff` adds it to a result, so that a wrong write is a mismatch.
pub fn display_writes(before: &[Value], after: &[Value]) -> String {
    let hex = |v: &Value| v.elements().iter().map(|x| format!("{:02x}", x.as_int())).collect::<String>();
    let mut out = String::new();
    for (i, (b, a)) in before.iter().zip(after).enumerate() {
        if matches!(a, Value::Slice(..)) && !a.same(b) {
            out.push_str(&format!(" [arg {} = hex:{}]", i + 1, hex(a)));
        }
    }
    out
}

/// Render a value the way JavaScript's `String(v)` would for the value's
/// TypeScript type. `undefined` stands for `None`.
pub fn display_js(v: &Value) -> String {
    match v {
        Value::Unit => "undefined".into(),
        Value::Bool(b) => b.to_string(),
        Value::Int(i) => i.to_string(),
        Value::F64(f) => js::number_to_string(*f),
        Value::Opt(None) => "undefined".into(),
        Value::Opt(Some(v)) => display_js(v),
        Value::Slice(..) | Value::Vec(_) => {
            v.elements().iter().map(display_js).collect::<Vec<_>>().join(",")
        }
        Value::Struct(fs) => format!("{{{}}}", fs.iter().map(display_js).collect::<Vec<_>>().join(",")),
    }
}
