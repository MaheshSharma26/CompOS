use crate::syntax::{Bin, Expr, Expression, Statement, Stmt};
use crate::Span;
use alloc::{collections::BTreeMap, string::String, vec::Vec};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Interval {
    pub min: i64,
    pub max: i64,
}
pub(crate) type Env = BTreeMap<String, Interval>;

#[derive(Debug)]
pub struct Access {
    pub span: Span,
    pub length: usize,
    pub interval: Interval,
    pub bounds_proven: bool,
    pub eliminated: bool,
    pub store: bool,
}
#[derive(Default, Debug)]
pub struct BoundsAnalysisReport {
    pub total_accesses: usize,
    pub checks_eliminated: usize,
    pub checks_retained: usize,
    pub details: Vec<Access>,
}

impl Interval {
    pub const TOP: Self = Self {
        min: i64::MIN,
        max: i64::MAX,
    };
    pub(crate) fn in_bounds(self, len: usize) -> bool {
        self.min >= 0 && self.min <= self.max && (self.max as u64) < len as u64
    }
    pub(crate) fn arithmetic(self, op: Bin, y: Self) -> Self {
        let x = self;
        let (a, b, c, d) = (x.min as i128, x.max as i128, y.min as i128, y.max as i128);
        match op {
            Bin::Add => Interval::wide(a + c, b + d),
            Bin::Sub => Interval::wide(a - d, b - c),
            Bin::Mul => {
                let ends = [a * c, a * d, b * c, b * d];
                Interval::wide(*ends.iter().min().unwrap(), *ends.iter().max().unwrap())
            }
            _ => Interval::TOP,
        }
    }
    fn point(x: i64) -> Self {
        Self { min: x, max: x }
    }
    fn wide(lo: i128, hi: i128) -> Self {
        match (i64::try_from(lo), i64::try_from(hi)) {
            (Ok(min), Ok(max)) => Self { min, max },
            _ => Self::TOP,
        }
    }
    fn hull(self, b: Self) -> Self {
        Self {
            min: self.min.min(b.min),
            max: self.max.max(b.max),
        }
    }
}
pub(crate) fn value(e: &Expr, env: &Env) -> Interval {
    use Expression::*;
    match &e.kind {
        Int(n) => Interval::point(*n),
        Name(n) => env.get(n).copied().unwrap_or(Interval::TOP),
        Unary(false, x) => {
            let r = value(x, env);
            Interval::wide(-(r.max as i128), -(r.min as i128))
        }
        Binary(op, x, y) => {
            let x = value(x, env);
            let y = value(y, env);
            x.arithmetic(*op, y)
        }
        _ => Interval::TOP,
    }
}

fn constrain(env: &mut Env, expr: &Expr, op: Bin, other: Interval) {
    let Expression::Name(n) = &expr.kind else {
        return;
    };
    let Some(r) = env.get_mut(n) else { return };
    let mut next = *r;
    match op {
        Bin::Lt => next.max = next.max.min(other.max.saturating_sub(1)),
        Bin::Le => next.max = next.max.min(other.max),
        Bin::Gt => next.min = next.min.max(other.min.saturating_add(1)),
        Bin::Ge => next.min = next.min.max(other.min),
        Bin::Eq => {
            next.min = next.min.max(other.min);
            next.max = next.max.min(other.max);
        }
        _ => return,
    }
    // Contradictory paths can keep their original overapproximation.
    if next.min <= next.max {
        *r = next;
    }
}
pub(crate) fn narrow(env: &mut Env, e: &Expr, truth: bool) {
    use Bin::*;
    if let Expression::Unary(true, x) = &e.kind {
        narrow(env, x, !truth);
        return;
    }
    let Expression::Binary(op, l, r) = &e.kind else {
        return;
    };
    if (*op == And && truth) || (*op == Or && !truth) {
        narrow(env, l, truth);
        narrow(env, r, truth);
        return;
    }
    let op = if truth {
        *op
    } else {
        match op {
            Lt => Ge,
            Le => Gt,
            Gt => Le,
            Ge => Lt,
            Ne => Eq,
            _ => return,
        }
    };
    let reverse = match op {
        Lt => Gt,
        Le => Ge,
        Gt => Lt,
        Ge => Le,
        Eq => Eq,
        _ => return,
    };
    let (left, right) = (value(l, env), value(r, env));
    constrain(env, l, op, right);
    constrain(env, r, reverse, left);
}
pub(crate) fn join(left: &mut Env, right: &Env) {
    for (n, r) in left {
        *r = r.hull(*right.get(n).unwrap_or(&Interval::TOP));
    }
}
// Nested loops are summarized conservatively in an enclosing loop's transfer.
// Their own guards and invariants are analyzed when their bytecode is emitted.
fn forget_writes(env: &mut Env, body: &[Stmt]) {
    for s in body {
        match &s.kind {
            Statement::Assign(e, _) => {
                if let Expression::Name(n) = &e.kind {
                    if let Some(r) = env.get_mut(n) {
                        *r = Interval::TOP;
                    }
                }
            }
            Statement::If(_, yes, no) => {
                forget_writes(env, yes);
                forget_writes(env, no);
            }
            Statement::While(_, body) => forget_writes(env, body),
            _ => {}
        }
    }
}
fn transfer(env: &mut Env, body: &[Stmt]) {
    let mut locals = Vec::new();
    for s in body {
        match &s.kind {
            Statement::Let(n, _, _, v) => {
                let r = v.as_ref().map_or(Interval::TOP, |x| value(x, env));
                env.insert(n.clone(), r);
                locals.push(n);
            }
            Statement::Assign(e, v) => {
                if let Expression::Name(n) = &e.kind {
                    let r = value(v, env);
                    env.insert(n.clone(), r);
                }
            }
            Statement::If(c, yes, no) => {
                let mut other = env.clone();
                narrow(env, c, true);
                narrow(&mut other, c, false);
                transfer(env, yes);
                transfer(&mut other, no);
                join(env, &other);
            }
            Statement::While(_, body) => forget_writes(env, body),
            Statement::Return(_) => break,
            _ => {}
        }
    }
    for n in locals {
        env.remove(n);
    }
}
pub(crate) fn loop_header(entry: &Env, cond: &Expr, body: &[Stmt]) -> Env {
    let mut header = entry.clone();
    loop {
        let mut back = header.clone();
        narrow(&mut back, cond, true);
        transfer(&mut back, body);
        let mut changed = false;
        for (n, r) in &mut header {
            let incoming = *back.get(n).unwrap_or(&Interval::TOP);
            // Each endpoint widens at most once; the entry state remains included.
            if incoming.min < r.min {
                r.min = i64::MIN;
                changed = true;
            }
            if incoming.max > r.max {
                r.max = i64::MAX;
                changed = true;
            }
        }
        if !changed {
            return header;
        }
    }
}
