use core::{arch::asm, hint::black_box};
use x86_64::structures::idt::InterruptStackFrame;
// Both paths execute the same concrete implementation bound to VLang kticks().
#[inline(never)]
fn service() {
    black_box(crate::cpu::ticks());
}

pub(crate) extern "x86-interrupt" fn interrupt(_: InterruptStackFrame) {
    service();
}

#[inline(always)]
pub fn stamp() -> u64 {
    let (lo, hi): (u32, u32);
    // SAFETY: x86_64 QEMU provides TSC and SSE2; fences order each read and asm declares both outputs.
    unsafe {
        asm!("lfence","rdtsc","lfence",out("eax")lo,out("edx")hi,options(nostack,preserves_flags));
    }
    ((hi as u64) << 32) | lo as u64
}

#[inline(never)]
pub fn direct() -> u64 {
    let a = stamp();
    service();
    stamp().wrapping_sub(a)
}
#[inline(never)]
pub fn trap() -> u64 {
    let a = stamp();
    // SAFETY: IDT vector 0x80 is installed at boot; its interrupt ABI restores the interrupted context.
    unsafe {
        asm!("int 0x80");
    }
    stamp().wrapping_sub(a)
}
