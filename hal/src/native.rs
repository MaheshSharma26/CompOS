//! Single-page SysV64 backend. Input is an immutable verified Program.
use alloc::vec::Vec;
use common::{Bin, Op, Syscall};

pub const LOCALS: usize = 128;
pub const OUTPUTS: usize = 1024;
#[repr(C)]
pub struct Output {
    pub count: u64,
    pub values: [i64; OUTPUTS],
}
pub struct NativeCode(Vec<u8>);
impl NativeCode {
    pub fn bytes(&self) -> &[u8] {
        &self.0
    }
}

enum Label {
    Pc(usize),
    Overflow,
    Gas,
    Bounds,
    Zero,
}
struct Emitter {
    bytes: Vec<u8>,
    array: Option<(usize, usize, usize)>, // owning slot, first backing slot, length
    branches: Vec<(usize, Label)>,
}
impl Emitter {
    fn emit(&mut self, bytes: &[u8]) {
        self.bytes.extend_from_slice(bytes);
    }
    fn branch(&mut self, opcode: &[u8], label: Label) {
        self.emit(opcode);
        self.branches.push((self.bytes.len(), label));
        self.emit(&[0; 4]);
    }
    fn exit(&mut self, status: u32) {
        self.emit(&[0xb8]);
        self.emit(&status.to_le_bytes());
        self.emit(&[0x4c, 0x89, 0xdc, 0xc3]); // mov rsp,r11; ret
    }
    fn local(&mut self, slot: usize, store: bool) -> Result<(), &'static str> {
        if slot >= LOCALS {
            return Err("JIT local limit");
        }
        if store {
            self.emit(&[0x58, 0x48, 0x89, 0x87]);
        }
        // pop rax; mov [rdi+disp32],rax
        else {
            self.emit(&[0xff, 0xb7]);
        } // push qword ptr [rdi+disp32]
        self.emit(&((slot * 8) as u32).to_le_bytes());
        Ok(())
    }
    fn op(&mut self, op: Op) -> Result<(), &'static str> {
        match op {
            Op::Int(n) => {
                self.emit(&[0x48, 0xb8]);
                self.emit(&n.to_le_bytes());
                self.emit(&[0x50]);
            }
            Op::Bool(b) => self.emit(&[0x6a, u8::from(b)]),
            Op::Array(n) => {
                let (_, base, len) = self.array.ok_or("unsupported array layout")?;
                if n != len {
                    return Err("unsupported array size");
                }
                for i in (base..base + len).rev() {
                    self.local(i, true)?;
                }
                self.emit(&[0x6a, 0]); // Single-array handle
            }
            Op::CheckBounds(n) => {
                self.emit(&[0x48, 0x81, 0x3c, 0x24]); // cmp [rsp], immediate
                self.emit(&u32::try_from(n).map_err(|_| "array length")?.to_le_bytes());
                self.branch(&[0x0f, 0x83], Label::Bounds);
            }
            Op::LoadArrChecked
            | Op::LoadArrUnchecked
            | Op::StoreArrChecked(_)
            | Op::StoreArrUnchecked(_) => {
                let (slot, base, len) = self.array.ok_or("unsupported array layout")?;
                let store = matches!(op, Op::StoreArrChecked(_) | Op::StoreArrUnchecked(_));
                if store {
                    if !matches!(op,Op::StoreArrChecked(i)|Op::StoreArrUnchecked(i) if i==slot) {
                        return Err("unsupported array alias");
                    }
                    self.emit(&[0x58, 0x59]); // value -> rax, index -> rcx
                } else {
                    self.emit(&[0x59, 0x58]);
                }
                // The HAL validates addresses independently of caller-provided opcodes.
                self.emit(&[0x48, 0x81, 0xf9]);
                self.emit(&(len as u32).to_le_bytes());
                self.branch(&[0x0f, 0x83], Label::Bounds);
                if store {
                    self.emit(&[0x48, 0x89, 0x84, 0xcf]);
                } else {
                    self.emit(&[0xff, 0xb4, 0xcf]);
                }
                self.emit(&((base * 8) as u32).to_le_bytes());
            }
            Op::Load(i) => self.local(i, false)?,
            Op::Store(i) => self.local(i, true)?,
            Op::Drop => self.emit(&[0x58]),
            Op::Neg => {
                self.emit(&[0x58, 0x48, 0xf7, 0xd8]);
                self.branch(&[0x0f, 0x80], Label::Overflow);
                self.emit(&[0x50]);
            }
            Op::Not => self.emit(&[0x58, 0x48, 0x83, 0xf0, 1, 0x50]),
            Op::Binary(b) => {
                self.emit(&[0x59, 0x58]); // right -> rcx, left -> rax
                match b {
                    Bin::Add | Bin::Sub | Bin::Mul => {
                        self.emit(match b {
                            Bin::Add => &[0x48, 0x01, 0xc8],
                            Bin::Sub => &[0x48, 0x29, 0xc8],
                            _ => &[0x48, 0x0f, 0xaf, 0xc1],
                        });
                        self.branch(&[0x0f, 0x80], Label::Overflow);
                    }
                    Bin::Div | Bin::Rem => {
                        self.emit(&[0x48, 0x85, 0xc9]); // test divisor
                        self.branch(&[0x0f, 0x84], Label::Zero);
                        self.emit(&[0x49, 0xb8]);
                        self.emit(&i64::MIN.to_le_bytes());
                        self.emit(&[0x4c, 0x39, 0xc0, 0x75, 0x0a, 0x48, 0x83, 0xf9, 0xff]);
                        self.branch(&[0x0f, 0x84], Label::Overflow);
                        self.emit(&[0x49, 0x89, 0xd0, 0x48, 0x99, 0x48, 0xf7, 0xf9]);
                        if b == Bin::Rem {
                            self.emit(&[0x48, 0x89, 0xd0]);
                        }
                        self.emit(&[0x4c, 0x89, 0xc2]); // restore gas
                    }
                    Bin::Eq | Bin::Ne | Bin::Lt | Bin::Le | Bin::Gt | Bin::Ge => {
                        let cc = match b {
                            Bin::Eq => 0x94,
                            Bin::Ne => 0x95,
                            Bin::Lt => 0x9c,
                            Bin::Le => 0x9e,
                            Bin::Gt => 0x9f,
                            _ => 0x9d,
                        };
                        self.emit(&[0x48, 0x39, 0xc8, 0x0f, cc, 0xc0, 0x0f, 0xb6, 0xc0]);
                    }
                    _ => return Err("unsupported JIT binary operator"),
                }
                self.emit(&[0x50]);
            }
            Op::Jump(t) => self.branch(&[0xe9], Label::Pc(t)),
            Op::JumpFalse(t) => {
                self.emit(&[0x58, 0x48, 0x85, 0xc0]);
                self.branch(&[0x0f, 0x84], Label::Pc(t));
            }
            Op::ConsumeGas => {
                self.emit(&[0x48, 0x85, 0xd2]);
                self.branch(&[0x0f, 0x84], Label::Gas);
                self.emit(&[0x48, 0xff, 0xca]);
            }
            Op::Sys(Syscall::Print) => {
                // rsi -> Output. Limit the index before writing the verified kprint argument.
                self.emit(&[0x48, 0x8b, 0x0e, 0x48, 0x81, 0xf9]);
                self.emit(&(OUTPUTS as u32).to_le_bytes());
                self.branch(&[0x0f, 0x83], Label::Gas);
                self.emit(&[0x58, 0x48, 0x89, 0x44, 0xce, 8, 0x48, 0xff, 0x06]);
            }
            Op::Return => self.exit(0),
            _ => return Err("unsupported JIT instruction (use the bytecode VM)"),
        }
        Ok(())
    }
}
// Native operands use the machine stack. Check the control-flow joins here so
// a safe caller cannot construct a NativeCode that pops its caller's frame.
fn validate<S>(ops: &[(S, Op)]) -> Result<(), &'static str> {
    if ops.len() > 4096 {
        return Err("native program exceeds one page");
    }
    let needs_gas = |pc: usize, op: Op| {
        matches!(op, Op::Sys(_)) || matches!(op,Op::Jump(to)|Op::JumpFalse(to) if to<=pc)
    };
    for (pc, (_, op)) in ops.iter().enumerate() {
        if needs_gas(pc, *op) && (pc == 0 || ops[pc - 1].1 != Op::ConsumeGas) {
            return Err("unmetered native instruction");
        }
        if let Op::Jump(to) | Op::JumpFalse(to) = *op {
            if to > ops.len()
                || ops
                    .get(to)
                    .is_some_and(|(_, target)| needs_gas(to, *target))
            {
                return Err("invalid native branch");
            }
        }
    }
    let mut heights = alloc::vec![None;ops.len()+1];
    let mut pending = alloc::vec![0usize];
    heights[0] = Some(0usize);
    while let Some(pc) = pending.pop() {
        let depth = heights[pc].unwrap();
        let Some((_, op)) = ops.get(pc) else {
            if depth != 0 {
                return Err("invalid native exit stack");
            }
            continue;
        };
        let (pop, push) = match op {
            Op::Int(_) | Op::Bool(_) | Op::Load(_) => (0, 1),
            Op::Store(_) | Op::Drop | Op::JumpFalse(_) | Op::Sys(Syscall::Print) => (1, 0),
            Op::Neg | Op::Not => (1, 1),
            Op::Binary(_) | Op::LoadArrChecked | Op::LoadArrUnchecked => (2, 1),
            Op::Array(n) => (*n, 1),
            Op::CheckBounds(_) => (1, 1),
            Op::StoreArrChecked(_) | Op::StoreArrUnchecked(_) => (2, 0),
            Op::Jump(_) | Op::ConsumeGas => (0, 0),
            Op::Return if depth == 0 => continue,
            Op::Return => return Err("invalid native return stack"),
            _ => return Err("unsupported JIT instruction (use the bytecode VM)"),
        };
        let next = depth.checked_sub(pop).ok_or("native stack underflow")? + push;
        if next > 128 {
            return Err("native stack limit");
        }
        let mut visit = |target: usize| -> Result<(), &'static str> {
            match heights[target] {
                None => {
                    heights[target] = Some(next);
                    pending.push(target);
                }
                Some(n) if n != next => return Err("inconsistent native stack depth"),
                _ => {}
            }
            Ok(())
        };
        if let Op::Jump(to) | Op::JumpFalse(to) = *op {
            visit(to)?;
        }
        if !matches!(op, Op::Jump(_)) {
            visit(pc + 1)?;
        }
    }
    Ok(())
}
pub fn lower<S>(ops: &[(S, Op)]) -> Result<NativeCode, &'static str> {
    validate(ops)?;
    // The single-array subset accepts literal initialization and element mutation.
    let base = ops
        .iter()
        .filter_map(|(_, op)| match op {
            Op::Store(i) | Op::Load(i) => Some(*i),
            _ => None,
        })
        .max()
        .unwrap_or(0)
        .checked_add(1)
        .ok_or("local limit")?;
    let mut array = None;
    for (pc, (_, op)) in ops.iter().enumerate() {
        if let Op::Array(len) = *op {
            let Some((_, Op::Store(slot))) = ops.get(pc + 1) else {
                return Err("array literal requires a local binding");
            };
            if array.is_some() || base > LOCALS || len > LOCALS - base {
                return Err("unsupported native array layout");
            }
            array = Some((*slot, base, len));
        }
    }
    let mut e = Emitter {
        array,
        bytes: Vec::new(),
        branches: Vec::new(),
    };
    let mut starts = Vec::new();
    e.emit(&[0x49, 0x89, 0xe3]); // save entry stack pointer in caller-saved r11
    for &(_, op) in ops {
        starts.push(e.bytes.len());
        e.op(op)?;
        if e.bytes.len() > 4096 {
            return Err("native program exceeds one page");
        }
    }
    starts.push(e.bytes.len());
    e.exit(0);
    let overflow = e.bytes.len();
    e.exit(1);
    let gas = e.bytes.len();
    e.exit(2);
    let zero = e.bytes.len();
    e.exit(3);
    let bounds = e.bytes.len();
    e.exit(4);
    if e.bytes.len() > 4096 {
        return Err("native program exceeds one page");
    }
    for (disp, label) in e.branches {
        let dest = match label {
            Label::Pc(pc) => *starts.get(pc).ok_or("invalid bytecode target")?,
            Label::Gas => gas,
            Label::Zero => zero,
            Label::Bounds => bounds,
            Label::Overflow => overflow,
        };
        e.bytes[disp..disp + 4].copy_from_slice(&((dest as i32) - (disp as i32 + 4)).to_le_bytes());
    }
    Ok(NativeCode(e.bytes))
}
