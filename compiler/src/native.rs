pub use hal::native::{NativeCode, Output, LOCALS, OUTPUTS};
pub fn compile(program: &crate::Program) -> Result<NativeCode, &'static str> {
    if program.code[program.main].array_locals > 1 {
        return Err("unsupported JIT instruction (multiple array locals)");
    }
    hal::native::lower(program.instructions("main").ok_or("missing main")?)
}
