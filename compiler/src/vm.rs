use crate::{syntax::Bin, Op, Program, Services, Span, Syscall, Type};
use alloc::{vec, vec::Vec};
use core::{borrow::Borrow, mem::size_of};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trap {
    DivideByZero,
    Overflow,
    Bounds,
    OutOfGas,
    InvalidInstruction,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fault {
    pub at: Span,
    pub cause: Trap,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    Finished,
    Yielded,
    SliceExpired,
}
#[derive(Clone)]
enum Value {
    Int(i64),
    Bool(bool),
    Array(Vec<i64>),
}
impl Value {
    fn int(self) -> Result<i64, Trap> {
        match self {
            Self::Int(n) => Ok(n),
            _ => Err(Trap::InvalidInstruction),
        }
    }
    fn boolean(self) -> Result<bool, Trap> {
        match self {
            Self::Bool(b) => Ok(b),
            _ => Err(Trap::InvalidInstruction),
        }
    }
}
struct Frame {
    function: usize,
    pc: usize,
    locals: Vec<Option<Value>>,
}
// An active task must always fetch from the same immutable verified program.
mod sealed {
    pub trait Handle {}
    impl Handle for &crate::Program {}
    impl Handle for alloc::rc::Rc<crate::Program> {}
}
pub trait ProgramHandle: Borrow<Program> + sealed::Handle {}
impl<T: Borrow<Program> + sealed::Handle> ProgramHandle for T {}

pub struct Task<P: ProgramHandle> {
    program: P,
    frames: Vec<Frame>,
    stack: Vec<Value>,
    gas: u64,
    released: usize,
    terminal: Option<Result<Stop, Fault>>,
}
impl<P: ProgramHandle> Task<P> {
    pub fn new(program: P, gas: u64) -> Self {
        let code = program.borrow();
        let main = Frame {
            function: code.main,
            pc: 0,
            locals: vec![None; code.code[code.main].slots],
        };
        Self {
            program,
            frames: vec![main],
            stack: Vec::new(),
            gas,
            released: 0,
            terminal: None,
        }
    }
    pub fn remaining_gas(&self) -> u64 {
        self.gas
    }
    /// Heap payload capacity, excluding allocator padding and shared bytecode.
    pub fn allocated_bytes(&self) -> usize {
        let array_bytes = |v: &Value| match v {
            Value::Array(a) => a.capacity() * size_of::<i64>(),
            _ => 0,
        };
        self.stack.capacity() * size_of::<Value>()
            + self.stack.iter().map(array_bytes).sum::<usize>()
            + self.frames.capacity() * size_of::<Frame>()
            + self
                .frames
                .iter()
                .map(|f| {
                    f.locals.capacity() * size_of::<Option<Value>>()
                        + f.locals.iter().flatten().map(array_bytes).sum::<usize>()
                })
                .sum::<usize>()
    }
    pub fn released_bytes(&self) -> usize {
        self.released
    }
    /// Gas charges calls and loop back-edges. Both budgets count these checkpoints.
    pub fn run_slice(&mut self, host: &mut impl Services, mut budget: u64) -> Result<Stop, Fault> {
        if let Some(result) = self.terminal {
            return result;
        }
        loop {
            let frame = self.frames.last_mut().expect("active task has a frame");
            let (at, op) = self.program.borrow().code[frame.function].ops[frame.pc];
            if matches!(op, Op::ConsumeGas) {
                match charge(&mut self.gas, &mut budget) {
                    Err(cause) => return self.finish(Err(Fault { at, cause })),
                    Ok(false) => return Ok(Stop::SliceExpired),
                    Ok(true) => {}
                }
            }
            frame.pc += 1;
            match self.step(op, host) {
                Ok(Some(Stop::Finished)) => return self.finish(Ok(Stop::Finished)),
                Ok(Some(s)) => return Ok(s),
                Ok(None) => {}
                Err(cause) => return self.finish(Err(Fault { at, cause })),
            }
        }
    }
    fn finish(&mut self, result: Result<Stop, Fault>) -> Result<Stop, Fault> {
        self.released = self.allocated_bytes();
        self.stack = Vec::new();
        self.frames = Vec::new();
        self.terminal = Some(result);
        result
    }
    fn pop(&mut self) -> Result<Value, Trap> {
        self.stack.pop().ok_or(Trap::InvalidInstruction)
    }
    fn frame(&mut self) -> &mut Frame {
        self.frames.last_mut().expect("active task has a frame")
    }
    fn step(&mut self, op: Op, host: &mut impl Services) -> Result<Option<Stop>, Trap> {
        match op {
            Op::Int(n) => self.stack.push(Value::Int(n)),
            Op::Bool(b) => self.stack.push(Value::Bool(b)),
            Op::Load(i) => {
                let v = self.frame().locals[i]
                    .clone()
                    .ok_or(Trap::InvalidInstruction)?;
                self.stack.push(v);
            }
            Op::Store(i) => {
                let v = self.pop()?;
                self.frame().locals[i] = Some(v);
            }
            Op::Drop => {
                self.pop()?;
            }
            Op::Array(n) => {
                let start = self
                    .stack
                    .len()
                    .checked_sub(n)
                    .ok_or(Trap::InvalidInstruction)?;
                let values = self
                    .stack
                    .drain(start..)
                    .map(Value::int)
                    .collect::<Result<Vec<_>, _>>()?;
                self.stack.push(Value::Array(values));
            }
            Op::CheckBounds(n) => match self.stack.last() {
                Some(Value::Int(i)) if *i >= 0 && (*i as u64) < n as u64 => {}
                _ => return Err(Trap::Bounds),
            },
            Op::LoadArrChecked | Op::LoadArrUnchecked => {
                let i = self.pop()?.int()?;
                let Value::Array(a) = self.pop()? else {
                    return Err(Trap::InvalidInstruction);
                };
                let value = *a.get(i as usize).ok_or(Trap::Bounds)?;
                self.stack.push(Value::Int(value));
            }
            Op::StoreArrChecked(slot) | Op::StoreArrUnchecked(slot) => {
                let value = self.pop()?.int()?;
                let index = self.pop()?.int()?;
                let Some(Value::Array(a)) = &mut self.frame().locals[slot] else {
                    return Err(Trap::InvalidInstruction);
                };
                *a.get_mut(index as usize).ok_or(Trap::Bounds)? = value;
            }
            Op::Neg => {
                let n = self.pop()?.int()?.checked_neg().ok_or(Trap::Overflow)?;
                self.stack.push(Value::Int(n));
            }
            Op::Not => {
                let b = self.pop()?.boolean()?;
                self.stack.push(Value::Bool(!b));
            }
            Op::Binary(op) => {
                let b = self.pop()?;
                let a = self.pop()?;
                self.stack.push(binary(op, a, b)?);
            }
            Op::Jump(pc) => self.frame().pc = pc,
            Op::JumpFalse(pc) => {
                if !self.pop()?.boolean()? {
                    self.frame().pc = pc;
                }
            }
            Op::Call(id) => {
                let c = &self.program.borrow().code[id];
                let mut locals = vec![None; c.slots];
                for i in (0..c.args).rev() {
                    locals[i] = Some(self.pop()?);
                }
                self.frames.push(Frame {
                    function: id,
                    pc: 0,
                    locals,
                });
            }
            Op::Return => {
                // The verifier leaves precisely one result for a non-void return.
                let frame = self.frames.pop().ok_or(Trap::InvalidInstruction)?;
                debug_assert!(
                    self.program.borrow().code[frame.function].result == Type::Void
                        || !self.stack.is_empty()
                );
                if self.frames.is_empty() {
                    return Ok(Some(Stop::Finished));
                }
            }
            Op::Sys(s) => match s {
                Syscall::Print => host.print(self.pop()?.int()?),
                Syscall::PrintBool => host.print_bool(self.pop()?.boolean()?),
                Syscall::Ticks => self.stack.push(Value::Int(host.ticks())),
                Syscall::Yield => return Ok(Some(Stop::Yielded)),
                Syscall::Draw => {
                    let color = self.pop()?.int()?;
                    let y = self.pop()?.int()?;
                    let x = self.pop()?.int()?;
                    host.draw(common::VgaCell::new(x, y, color).ok_or(Trap::Bounds)?);
                }
            },
            Op::ConsumeGas => {}
        }
        Ok(None)
    }
}
fn binary(op: Bin, a: Value, b: Value) -> Result<Value, Trap> {
    use Bin::*;
    if let Value::Bool(a) = a {
        let b = b.boolean()?;
        return match op {
            Eq => Ok(Value::Bool(a == b)),
            Ne => Ok(Value::Bool(a != b)),
            _ => Err(Trap::InvalidInstruction),
        };
    }
    let (a, b) = (a.int()?, b.int()?);
    Ok(match op {
        Eq => Value::Bool(a == b),
        Ne => Value::Bool(a != b),
        Lt => Value::Bool(a < b),
        Le => Value::Bool(a <= b),
        Gt => Value::Bool(a > b),
        Ge => Value::Bool(a >= b),
        _ => Value::Int(
            match op {
                Add => a.checked_add(b),
                Sub => a.checked_sub(b),
                Mul => a.checked_mul(b),
                Div | Rem if b == 0 => return Err(Trap::DivideByZero),
                Div => a.checked_div(b),
                Rem => a.checked_rem(b),
                _ => return Err(Trap::InvalidInstruction),
            }
            .ok_or(Trap::Overflow)?,
        ),
    })
}

pub(crate) fn charge(gas: &mut u64, budget: &mut u64) -> Result<bool, Trap> {
    if *gas == 0 {
        return Err(Trap::OutOfGas);
    }
    if *budget == 0 {
        return Ok(false);
    }
    *gas -= 1;
    *budget -= 1;
    Ok(true)
}
