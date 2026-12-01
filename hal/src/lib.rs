#![no_std]
#![deny(unsafe_op_in_unsafe_fn)]
#![cfg_attr(
    all(target_os = "none", feature = "kernel-hardware"),
    feature(abi_x86_interrupt)
)]
extern crate alloc;
#[cfg(all(target_os = "none", feature = "kernel-hardware"))]
mod boot_wx;
#[cfg(all(target_os = "none", feature = "kernel-hardware"))]
pub mod clock;
#[cfg(all(target_os = "none", feature = "kernel-hardware"))]
pub mod console;
#[cfg(all(target_os = "none", feature = "kernel-hardware"))]
pub mod cpu;
#[cfg(all(target_os = "none", feature = "kernel-hardware"))]
pub mod jit;
#[cfg(all(target_os = "none", feature = "kernel-hardware"))]
pub mod memory;
pub mod native;
#[cfg(all(target_os = "none", feature = "qemu-tests"))]
pub mod qemu;
#[cfg(all(target_os = "none", feature = "kernel-hardware"))]
pub use x86_64::instructions::{hlt, interrupts::without_interrupts};

/// Supply the safe continuation for the unique loader-owned entry point.
#[macro_export]
macro_rules! entry {
    ($main:path) => {
        const _: () = {
            #[export_name = "compos_kernel_main"]
            extern "Rust" fn kernel_entry() -> ! {
                let continuation: fn() -> ! = $main;
                continuation()
            }
        };
    };
}
#[cfg(all(target_os = "none", feature = "kernel-hardware"))]
mod boot {
    use bootloader::{entry_point, BootInfo};
    use x86_64::instructions::{hlt, interrupts};
    extern "Rust" {
        fn compos_kernel_main() -> !;
    }
    entry_point!(start);
    fn start(info: &'static BootInfo) -> ! {
        interrupts::disable();
        crate::console::init(info.physical_memory_offset);
        crate::log!("CompOS phase 7\n");
        crate::cpu::init();
        crate::memory::init(info);
        interrupts::int3();
        crate::log!("PASS breakpoint resumed\n");
        interrupts::enable();
        while crate::cpu::ticks() == 0 {
            hlt();
        }
        crate::log!("PASS timer\nREADY keyboard\n");
        // SAFETY: entry! exports exactly one Rust-ABI, parameterless, diverging
        // continuation. Interrupt handlers and the heap are ready before this call.
        unsafe { compos_kernel_main() }
    }
    #[panic_handler]
    fn panic(info: &core::panic::PanicInfo) -> ! {
        interrupts::disable();
        crate::log!("PANIC {}\n", info);
        #[cfg(feature = "qemu-tests")]
        {
            crate::log!("[failed]\n");
            crate::qemu::exit_qemu(crate::qemu::QemuExitCode::Failed);
        }
        #[cfg(not(feature = "qemu-tests"))]
        loop {
            hlt();
        }
    }
}
