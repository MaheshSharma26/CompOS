use crate::ranges::{self, Access, BoundsAnalysisReport, Env, Interval};
use crate::{syntax::*, Diagnostic, Span, Syscall, Type};
use alloc::{string::String, vec, vec::Vec};
type R<T> = Result<T, Diagnostic>;
pub(crate) const STACK: usize = 128;
const LOCALS: usize = 128;
const FRAMES: usize = 16;

pub use common::Op;
#[derive(Debug)]
pub(crate) struct Code {
    pub ops: Vec<(Span, Op)>,
    pub slots: usize,
    pub array_locals: usize,
    pub args: usize,
    pub result: Type,
    peak: usize,
}
#[derive(Debug)]
pub struct Program {
    pub(crate) code: Vec<Code>,
    pub(crate) main: usize,
    names: Vec<String>,
    pub bounds: BoundsAnalysisReport,
}
impl Program {
    pub fn instructions(&self, name: &str) -> Option<&[(Span, Op)]> {
        let id = self.names.iter().position(|n| n == name)?;
        Some(&self.code[id].ops)
    }
}
pub fn verify(functions: &[Function], granted_caps: crate::CapSet) -> R<Program> {
    verify_with_options(functions, granted_caps, true)
}
pub fn verify_with_options(
    functions: &[Function],
    granted_caps: crate::CapSet,
    opt_bounds_elision: bool,
) -> R<Program> {
    let mut bounds = BoundsAnalysisReport::default();
    let mut names = Vec::new();
    let mut code = Vec::new();
    for f in functions {
        if names.contains(&f.name) || builtin(&f.name).is_some() {
            return Err(f.at.error("duplicate or reserved function"));
        }
        names.push(f.name.clone());
    }
    let main = names
        .iter()
        .position(|n| n == "main")
        .ok_or_else(|| Span { line: 1, column: 1 }.error("missing fn main()"))?;
    if !functions[main].params.is_empty() || functions[main].result != Type::Void {
        return Err(functions[main]
            .at
            .error("main must take no arguments and return void"));
    }
    for f in functions {
        let mut c = Builder {
            env: Env::new(),
            report: &mut bounds,
            opt_bounds_elision,
            granted_caps,
            functions,
            vars: Vec::new(),
            loop_floor: 0,
            depth: 0,
            result: f.result,
            code: Code {
                ops: Vec::new(),
                slots: 0,
                array_locals: 0,
                args: f.params.len(),
                result: f.result,
                peak: 0,
            },
        };
        for (name, ty) in &f.params {
            c.declare(f.at, name, *ty, false, true)?;
        }
        let exits = c.block(&f.body)?;
        if !exits {
            if f.result != Type::Void {
                return Err(f.at.error("missing return on a reachable path"));
            }
            c.emit(f.at, Op::Return, 0, 0)?;
        }
        code.push(c.code);
    }
    let mut done = vec![None; code.len()];
    for (id, function) in functions.iter().enumerate() {
        let mut path = Vec::new();
        measure(id, &code, &mut path, &mut done, function.at)?;
    }
    Ok(Program {
        code,
        main,
        names,
        bounds,
    })
}
/// Conservative call-chain bound: a caller can retain at most its local operand peak.
fn measure(
    id: usize,
    code: &[Code],
    path: &mut Vec<usize>,
    done: &mut [Option<(usize, usize)>],
    at: Span,
) -> R<(usize, usize)> {
    if path.contains(&id) {
        return Err(at.error("recursion has no static stack bound"));
    }
    if path.len() >= FRAMES {
        return Err(at.error("call stack limit exceeded"));
    }
    if let Some(bound) = done[id] {
        return Ok(bound);
    }
    path.push(id);
    let (mut frames, mut stack) = (1, code[id].peak);
    for &(site, op) in &code[id].ops {
        if let Op::Call(target) = op {
            let (f, s) = measure(target, code, path, done, site)?;
            frames = frames.max(1 + f);
            stack = stack.max(code[id].peak + s);
            if frames > FRAMES || stack > STACK {
                return Err(site.error("static stack limit exceeded"));
            }
        }
    }
    path.pop();
    done[id] = Some((frames, stack));
    Ok((frames, stack))
}
fn builtin(n: &str) -> Option<Syscall> {
    Syscall::ALL.into_iter().find(|s| s.signature().0 == n)
}
#[derive(Clone)]
struct Var {
    name: String,
    ty: Type,
    slot: usize,
    mutable: bool,
    definite: bool,
    possible: bool,
}
struct Builder<'a> {
    env: Env,
    report: &'a mut BoundsAnalysisReport,
    opt_bounds_elision: bool,
    granted_caps: crate::CapSet,
    functions: &'a [Function],
    vars: Vec<Var>,
    loop_floor: usize,
    depth: usize,
    result: Type,
    code: Code,
}
fn same(at: Span, a: Type, b: Type) -> R<()> {
    if a == b {
        Ok(())
    } else {
        Err(at.error(alloc::format!("expected {b:?}, found {a:?}")))
    }
}
fn known(e: &Expr) -> Option<i64> {
    use Expression::*;
    match &e.kind {
        Int(n) => Some(*n),
        Unary(false, x) => known(x)?.checked_neg(),
        Binary(op, a, b) => {
            let (a, b) = (known(a)?, known(b)?);
            match op {
                Bin::Add => a.checked_add(b),
                Bin::Sub => a.checked_sub(b),
                Bin::Mul => a.checked_mul(b),
                Bin::Div => a.checked_div(b),
                Bin::Rem => a.checked_rem(b),
                _ => None,
            }
        }
        _ => None,
    }
}
impl Builder<'_> {
    fn emit(&mut self, at: Span, op: Op, pop: usize, push: usize) -> R<usize> {
        self.depth = next_depth(self.depth, pop, push).ok_or_else(|| {
            at.error("operand stack limit exceeded or inconsistent operand stack")
        })?;
        self.code.peak = self.code.peak.max(self.depth);
        let pc = self.code.ops.len();
        self.code.ops.push((at, op));
        Ok(pc)
    }
    fn patch(&mut self, pc: usize) {
        let end = self.code.ops.len();
        match &mut self.code.ops[pc].1 {
            Op::Jump(t) | Op::JumpFalse(t) => *t = end,
            _ => unreachable!(),
        }
    }
    fn var(&self, at: Span, n: &str) -> R<usize> {
        self.vars
            .iter()
            .position(|v| v.name == n)
            .ok_or_else(|| at.error(alloc::format!("unknown variable {n}")))
    }
    fn declare(&mut self, at: Span, n: &str, ty: Type, mutable: bool, init: bool) -> R<()> {
        if ty == Type::Void {
            return Err(at.error("void cannot be stored"));
        }
        if self.vars.iter().any(|v| v.name == n) {
            return Err(at.error("duplicate local name"));
        }
        let slot = self.code.slots;
        if slot >= LOCALS {
            return Err(at.error("local slot limit exceeded"));
        }
        self.code.slots += 1;
        if matches!(ty, Type::Array(_)) {
            self.code.array_locals += 1;
        }
        self.env.insert(n.into(), Interval::TOP);
        self.vars.push(Var {
            name: n.into(),
            ty,
            slot,
            mutable,
            definite: init,
            possible: init,
        });
        Ok(())
    }
    fn block(&mut self, body: &[Stmt]) -> R<bool> {
        let outer = self.vars.len();
        let mut exits = false;
        for s in body {
            if exits {
                return Err(s.at.error("unreachable statement"));
            }
            exits = self.stmt(s)?;
        }
        for v in self.vars.drain(outer..) {
            self.env.remove(&v.name);
        }
        Ok(exits)
    }
    fn stmt(&mut self, s: &Stmt) -> R<bool> {
        use Statement::*;
        let at = s.at;
        match &s.kind {
            Let(n, m, t, v) => {
                let inferred = v.as_ref().map(|e| self.expr(e)).transpose()?;
                let ty = t
                    .or(inferred)
                    .ok_or_else(|| at.error("uninitialized binding needs a type"))?;
                if let Some(actual) = inferred {
                    same(at, actual, ty)?;
                }
                let range = v
                    .as_ref()
                    .map_or(Interval::TOP, |x| ranges::value(x, &self.env));
                self.declare(at, n, ty, *m, v.is_some())?;
                self.env.insert(n.clone(), range);
                if v.is_some() {
                    self.emit(at, Op::Store(self.code.slots - 1), 1, 0)?;
                }
            }
            Assign(lhs, rhs) => match &lhs.kind {
                Expression::Name(n) => {
                    let i = self.var(at, n)?;
                    let v = self.vars[i].clone();
                    if !v.mutable && (v.possible || i < self.loop_floor) {
                        return Err(at.error("immutable variable may already be initialized"));
                    }
                    let ty = self.expr(rhs)?;
                    same(at, ty, v.ty)?;
                    self.emit(at, Op::Store(v.slot), 1, 0)?;
                    self.vars[i].definite = true;
                    self.vars[i].possible = true;
                    let range = ranges::value(rhs, &self.env);
                    self.env.insert(n.clone(), range);
                }
                Expression::Index(base, index) => {
                    let Expression::Name(n) = &base.kind else {
                        return Err(at.error("indexed assignment requires an array variable"));
                    };
                    let i = self.var(at, n)?;
                    let v = self.vars[i].clone();
                    if !v.mutable || !v.definite {
                        return Err(
                            at.error("indexed assignment requires initialized mutable array")
                        );
                    }
                    let elided = self.index(v.ty, index, true)?;
                    let ty = self.expr(rhs)?;
                    same(at, ty, Type::I64)?;
                    self.emit(
                        at,
                        if elided {
                            Op::StoreArrUnchecked(v.slot)
                        } else {
                            Op::StoreArrChecked(v.slot)
                        },
                        2,
                        0,
                    )?;
                }
                _ => return Err(at.error("invalid assignment target")),
            },
            Eval(e) => {
                if self.expr(e)? != Type::Void {
                    self.emit(at, Op::Drop, 1, 0)?;
                }
            }
            Return(e) => {
                let t = if let Some(e) = e {
                    self.expr(e)?
                } else {
                    Type::Void
                };
                same(at, t, self.result)?;
                self.emit(at, Op::Return, usize::from(t != Type::Void), 0)?;
                return Ok(true);
            }
            If(cond, yes, no) => {
                let ty = self.expr(cond)?;
                same(cond.at, ty, Type::Bool)?;
                let branch = self.emit(at, Op::JumpFalse(0), 1, 0)?;
                let before = self.vars.clone();
                let mut other_env = self.env.clone();
                ranges::narrow(&mut self.env, cond, true);
                ranges::narrow(&mut other_env, cond, false);
                let y = self.block(yes)?;
                let yes_env = core::mem::replace(&mut self.env, other_env);
                let after = self.vars.clone();
                let end = self.emit(at, Op::Jump(0), 0, 0)?;
                self.patch(branch);
                self.vars = before;
                let n = self.block(no)?;
                if n {
                    self.env = yes_env;
                } else if !y {
                    ranges::join(&mut self.env, &yes_env);
                }
                self.patch(end);
                for (v, other) in self.vars.iter_mut().zip(after) {
                    if n {
                        *v = other
                    } else if !y {
                        v.definite &= other.definite;
                        v.possible |= other.possible;
                    }
                }
                return Ok(y && n);
            }
            While(cond, body) => {
                self.env = ranges::loop_header(&self.env, cond, body);
                let mut exit = self.env.clone();
                ranges::narrow(&mut exit, cond, false);
                let start = self.code.ops.len();
                let ty = self.expr(cond)?;
                same(at, ty, Type::Bool)?;
                let branch = self.emit(at, Op::JumpFalse(0), 1, 0)?;
                let before = self.vars.clone();
                let floor = self.loop_floor;
                self.loop_floor = self.vars.len();
                ranges::narrow(&mut self.env, cond, true);
                self.block(body)?;
                self.env = exit;
                self.loop_floor = floor;
                self.vars = before;
                self.emit(at, Op::ConsumeGas, 0, 0)?;
                self.emit(at, Op::Jump(start), 0, 0)?;
                self.patch(branch);
            }
        }
        Ok(false)
    }
    fn index(&mut self, ty: Type, e: &Expr, store: bool) -> R<bool> {
        let Type::Array(len) = ty else {
            return Err(e.at.error("index requires array"));
        };
        let it = self.expr(e)?;
        same(e.at, it, Type::I64)?;
        if let Some(i) = known(e) {
            if i < 0 || i as u64 >= len as u64 {
                return Err(e.at.error("constant index out of bounds"));
            }
        }
        let interval = known(e).map_or_else(
            || ranges::value(e, &self.env),
            |n| Interval { min: n, max: n },
        );
        let proven = interval.in_bounds(len);
        let eliminated = proven && self.opt_bounds_elision;
        self.report.total_accesses += 1;
        self.report.details.push(Access {
            span: e.at,
            length: len,
            interval,
            bounds_proven: proven,
            eliminated,
            store,
        });
        if eliminated {
            self.report.checks_eliminated += 1;
        } else {
            self.report.checks_retained += 1;
            self.emit(e.at, Op::CheckBounds(len), 0, 0)?;
        }
        Ok(eliminated)
    }
    fn expr(&mut self, e: &Expr) -> R<Type> {
        use Expression::*;
        let at = e.at;
        Ok(match &e.kind {
            Int(n) => {
                self.emit(at, Op::Int(*n), 0, 1)?;
                Type::I64
            }
            Bool(b) => {
                self.emit(at, Op::Bool(*b), 0, 1)?;
                Type::Bool
            }
            Name(n) => {
                let v = &self.vars[self.var(at, n)?];
                if !v.definite {
                    return Err(at.error("possibly uninitialized read"));
                }
                let ty = v.ty;
                self.emit(at, Op::Load(v.slot), 0, 1)?;
                ty
            }
            Array(v) => {
                if v.is_empty() || v.len() > 256 {
                    return Err(at.error("array length must be 1..256"));
                }
                for item in v {
                    let t = self.expr(item)?;
                    same(item.at, t, Type::I64)?;
                }
                self.emit(at, Op::Array(v.len()), v.len(), 1)?;
                Type::Array(v.len())
            }
            Index(base, i) => {
                let t = self.expr(base)?;
                let elided = self.index(t, i, false)?;
                self.emit(
                    at,
                    if elided {
                        Op::LoadArrUnchecked
                    } else {
                        Op::LoadArrChecked
                    },
                    2,
                    1,
                )?;
                Type::I64
            }
            Unary(not, x) => {
                let t = self.expr(x)?;
                same(at, t, if *not { Type::Bool } else { Type::I64 })?;
                self.emit(at, if *not { Op::Not } else { Op::Neg }, 1, 1)?;
                t
            }
            Binary(op, a, b) => {
                let left = self.expr(a)?;
                if matches!(op, Bin::And | Bin::Or) {
                    same(at, left, Type::Bool)?;
                    let base = self.depth - 1;
                    if *op == Bin::Or {
                        self.emit(at, Op::Not, 1, 1)?;
                    }
                    let branch = self.emit(at, Op::JumpFalse(0), 1, 0)?;
                    let saved = self.env.clone();
                    ranges::narrow(&mut self.env, a, *op == Bin::And);
                    let right = self.expr(b)?;
                    self.env = saved;
                    same(at, right, Type::Bool)?;
                    let end = self.emit(at, Op::Jump(0), 0, 0)?;
                    self.patch(branch);
                    self.depth = base;
                    self.emit(at, Op::Bool(*op == Bin::Or), 0, 1)?;
                    self.patch(end);
                    Type::Bool
                } else {
                    let right = self.expr(b)?;
                    same(at, right, left)?;
                    if !matches!(op, Bin::Eq | Bin::Ne) || left != Type::Bool {
                        same(at, left, Type::I64)?;
                    }
                    self.emit(at, Op::Binary(*op), 2, 1)?;
                    if matches!(op, Bin::Add | Bin::Sub | Bin::Mul | Bin::Div | Bin::Rem) {
                        Type::I64
                    } else {
                        Type::Bool
                    }
                }
            }
            Call(n, args) => {
                let (op, params, result) = if let Some(s) = builtin(n) {
                    let required_cap = s.required_cap();
                    if !self.granted_caps.contains(required_cap) {
                        let granted_caps = self.granted_caps;
                        return Err(Diagnostic {
                            at,
                            kind: crate::DiagnosticKind::CapabilityDenied {
                                primitive: s, required_cap, granted_caps, span: at,
                            },
                            message: alloc::format!("CapabilityDenied: {n} requires {required_cap}; granted {granted_caps}"),
                        });
                    }
                    let (_, p, r) = s.signature();
                    (Op::Sys(s), p.to_vec(), r)
                } else {
                    let id = self
                        .functions
                        .iter()
                        .position(|f| f.name == *n)
                        .ok_or_else(|| at.error("unknown function"))?;
                    let f = &self.functions[id];
                    (
                        Op::Call(id),
                        f.params.iter().map(|p| p.1).collect(),
                        f.result,
                    )
                };
                if params.len() != args.len() {
                    return Err(at.error("wrong argument count"));
                }
                for (arg, expected) in args.iter().zip(params) {
                    let actual = self.expr(arg)?;
                    same(arg.at, actual, expected)?;
                }
                self.emit(at, Op::ConsumeGas, 0, 0)?;
                self.emit(at, op, args.len(), usize::from(result != Type::Void))?;
                result
            }
        })
    }
}

pub(crate) fn next_depth(depth: usize, pop: usize, push: usize) -> Option<usize> {
    depth
        .checked_sub(pop)?
        .checked_add(push)
        .filter(|v| *v <= STACK)
}
