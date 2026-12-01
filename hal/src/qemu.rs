#[repr(u32)]
pub enum QemuExitCode {
    Success = 0x10,
    Failed = 0x11,
}
pub fn exit_qemu(code: QemuExitCode) -> ! {
    // SAFETY: the test machine reserves port 0xf4 for the isa-debug-exit device.
    unsafe {
        x86_64::instructions::port::Port::<u32>::new(0xf4).write(code as u32);
    }
    loop {
        crate::hlt();
    }
}
