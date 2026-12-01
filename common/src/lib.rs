#![no_std]
#![forbid(unsafe_code)]

use core::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CapSet(u8);

impl CapSet {
    pub const NONE: Self = Self(0);
    pub const PRINT: Self = Self(1);
    pub const TIMER: Self = Self(2);
    pub const VGA: Self = Self(4);
    pub const SCHED: Self = Self(8);
    pub const ALL: Self = Self(15);
    const NAMES: [(&'static str, Self); 4] = [
        ("print", Self::PRINT),
        ("timer", Self::TIMER),
        ("vga", Self::VGA),
        ("sched", Self::SCHED),
    ];

    pub const fn contains(self, required: Self) -> bool {
        self.0 & required.0 == required.0
    }
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
    pub fn from_str_list(list: &str) -> Result<Self, &'static str> {
        match list {
            "all" => Ok(Self::ALL),
            "none" => Ok(Self::NONE),
            _ => list.split(',').try_fold(Self::NONE, |caps, word| {
                Self::NAMES
                    .iter()
                    .find(|(name, _)| *name == word)
                    .map(|(_, cap)| caps.union(*cap))
                    .ok_or(
                        "expected comma-separated print,timer,vga,sched or standalone none or all",
                    )
            }),
        }
    }
    pub fn display_names(self) -> impl fmt::Display {
        self
    }
}
impl fmt::Display for CapSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if *self == Self::NONE {
            return f.write_str("none");
        }
        let mut separator = "";
        for (name, cap) in Self::NAMES {
            if self.contains(cap) {
                f.write_str(separator)?;
                f.write_str(name)?;
                separator = ",";
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Type {
    I64,
    Bool,
    Array(usize),
    Void,
}

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Syscall {
    Print = 0,
    PrintBool = 1,
    Ticks = 2,
    Yield = 3,
    Draw = 4,
}

impl Syscall {
    pub const fn required_cap(self) -> CapSet {
        match self {
            Self::Print | Self::PrintBool => CapSet::PRINT,
            Self::Ticks => CapSet::TIMER,
            Self::Yield => CapSet::SCHED,
            Self::Draw => CapSet::VGA,
        }
    }
    pub const ALL: [Self; 5] = [
        Self::Print,
        Self::PrintBool,
        Self::Ticks,
        Self::Yield,
        Self::Draw,
    ];
    pub fn signature(self) -> (&'static str, &'static [Type], Type) {
        use Type::*;
        match self {
            Self::Print => ("kprint", &[I64], Void),
            Self::PrintBool => ("kprint_bool", &[Bool], Void),
            Self::Ticks => ("kticks", &[], I64),
            Self::Yield => ("kyield", &[], Void),
            Self::Draw => ("kdraw", &[I64, I64, I64], Void),
        }
    }
}
/// A validated cell in the 80 by 25 VGA text buffer with an 8-bit color attribute.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VgaCell {
    x: u8,
    y: u8,
    color: u8,
}
impl VgaCell {
    pub fn new(x: i64, y: i64, color: i64) -> Option<Self> {
        if !(0..80).contains(&x) || !(0..25).contains(&y) {
            return None;
        }
        Some(Self {
            x: x as u8,
            y: y as u8,
            color: u8::try_from(color).ok()?,
        })
    }
    pub fn coordinates(self) -> (u8, u8, u8) {
        (self.x, self.y, self.color)
    }
}
/// Implemented by the embedding kernel or a host test.
pub trait Services {
    fn print(&mut self, value: i64);
    fn print_bool(&mut self, value: bool);
    fn ticks(&mut self) -> i64;
    fn draw(&mut self, cell: VgaCell);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bin {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Int(i64),
    Bool(bool),
    Load(usize),
    Store(usize),
    Array(usize),
    CheckBounds(usize),
    LoadArrChecked,
    LoadArrUnchecked,
    StoreArrChecked(usize),
    StoreArrUnchecked(usize),
    Neg,
    Not,
    Binary(Bin),
    Jump(usize),
    JumpFalse(usize),
    Call(usize),
    Sys(Syscall),
    Return,
    Drop,
    ConsumeGas,
}

#[cfg(kani)]
mod kani_proofs;
