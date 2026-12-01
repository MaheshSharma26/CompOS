#![no_std]
#![cfg_attr(not(test), no_main)]
#![forbid(unsafe_code)]
#[cfg(target_os = "none")]
extern crate alloc;

#[cfg(target_os = "none")]
use alloc::{boxed::Box, string::String, vec::Vec};
#[cfg(target_os = "none")]
use hal::{console, cpu, log, memory};
#[cfg(target_os = "none")]
mod bench;
#[cfg(target_os = "none")]
mod jit;
#[cfg(target_os = "none")]
mod shell;
#[cfg(target_os = "none")]
mod tasks;
#[cfg(target_os = "none")]
mod tcb;

#[cfg(target_os = "none")]
hal::entry!(kernel_main);
#[cfg(target_os = "none")]
fn kernel_main() -> ! {
    {
        let boxed = Box::new(37u64);
        let mut values = Vec::new();
        values.extend(0..256u64);
        let mut name = String::from("Comp");
        name.push_str("OS");
        assert_eq!(
            (*boxed, values.iter().sum::<u64>(), name.as_str()),
            (37, 32640, "CompOS")
        );
    }
    log!("PASS heap\n");
    shell::start()
}

// The runnable binary targets bare metal. Host Cargo checks also type-check this root.
#[cfg(all(not(target_os = "none"), not(test)))]
#[panic_handler]
fn host_panic(_: &core::panic::PanicInfo) -> ! {
    loop {
        core::hint::spin_loop();
    }
}
