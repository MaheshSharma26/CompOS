use crate::log;
use compiler::native::{Output, OUTPUTS};
pub use hal::jit::{active, test, Writable};
pub fn run(name: &str, program: &compiler::Program) -> Result<(), &'static str> {
    let code = compiler::native::compile(program)?;
    let page = Writable::allocate()?.emit(&code).seal();
    let mut out = Output {
        count: 0,
        values: [0; OUTPUTS],
    };
    let status = page.execute(&mut out);
    for v in &out.values[..out.count as usize] {
        log!("{}\n", v);
    }
    match status {
        0 => {
            log!("Finished {} (JIT)\n", name);
            Ok(())
        }
        1 => Err("native task fault: Overflow"),
        2 => Err("native task fault: OutOfGas"),
        3 => Err("native task fault: DivideByZero"),
        4 => Err("native task fault: Bounds"),
        _ => Err("invalid native status"),
    }
}
