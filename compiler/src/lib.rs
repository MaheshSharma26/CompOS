#![no_std]
#![forbid(unsafe_code)]
extern crate alloc;
#[cfg(test)]
extern crate std;

use alloc::string::String;
pub mod native;
mod ranges;
pub mod syntax;
pub use ranges::{Access, BoundsAnalysisReport, Interval};
mod verify;
mod vm;
pub use common::{CapSet, Services, Syscall, Type};
pub use verify::{verify, verify_with_options, Op, Program};
pub use vm::{Fault, Stop, Task, Trap};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub line: usize,
    pub column: usize,
}
#[derive(Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub at: Span,
    pub message: String,
    pub kind: DiagnosticKind,
}
#[derive(Debug, PartialEq, Eq)]
pub enum DiagnosticKind {
    Language,
    CapabilityDenied {
        primitive: Syscall,
        required_cap: CapSet,
        granted_caps: CapSet,
        span: Span,
    },
}
impl Span {
    fn error(self, message: impl Into<String>) -> Diagnostic {
        Diagnostic {
            at: self,
            message: message.into(),
            kind: DiagnosticKind::Language,
        }
    }
}
pub fn compile_with_caps(source: &str, granted_caps: CapSet) -> Result<Program, Diagnostic> {
    compile_with_options(source, granted_caps, true)
}
pub fn compile_with_options(
    source: &str,
    granted_caps: CapSet,
    opt_bounds_elision: bool,
) -> Result<Program, Diagnostic> {
    verify_with_options(&syntax::parse(source)?, granted_caps, opt_bounds_elision)
}
/// Compatibility entry point for hosts that grant the full set of services.
pub fn compile(source: &str) -> Result<Program, Diagnostic> {
    compile_with_caps(source, CapSet::ALL)
}
#[cfg(test)]
mod tests;

#[cfg(kani)]
mod kani_proofs;
