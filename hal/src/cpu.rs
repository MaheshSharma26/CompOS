use core::sync::atomic::{AtomicU64, Ordering};
use pc_keyboard::{layouts::Us104Key, DecodedKey, HandleControl, Keyboard, ScancodeSet1};
use pic8259::ChainedPics;
use spin::{Mutex, Once};
use x86_64::{
    instructions::{
        hlt,
        port::Port,
        segmentation::{Segment, CS},
        tables::load_tss,
    },
    structures::{
        gdt::{Descriptor, GlobalDescriptorTable},
        idt::{InterruptDescriptorTable, InterruptStackFrame, PageFaultErrorCode},
        tss::TaskStateSegment,
    },
    VirtAddr,
};
const TIMER: u8 = 32;
const KEY: u8 = 33;
struct Input {
    bytes: [u8; 256],
    read: u8,
    write: u8,
}
static INPUT: Mutex<Input> = Mutex::new(Input {
    bytes: [0; 256],
    read: 0,
    write: 0,
});

pub fn read_key() -> Option<u8> {
    x86_64::instructions::interrupts::without_interrupts(|| {
        let mut q = INPUT.lock();
        if q.read == q.write {
            return None;
        }
        let byte = q.bytes[q.read as usize];
        q.read = q.read.wrapping_add(1);
        Some(byte)
    })
}
static CLOCK: AtomicU64 = AtomicU64::new(0);
// SAFETY: vectors 32..48 are reserved for the two PC interrupt controllers.
static PICS: Mutex<ChainedPics> = Mutex::new(unsafe { ChainedPics::new(TIMER, 40) });
static KEYBOARD: Mutex<Keyboard<Us104Key, ScancodeSet1>> = Mutex::new(Keyboard::new(
    ScancodeSet1::new(),
    Us104Key,
    HandleControl::Ignore,
));
#[repr(align(16))]
struct Stack([u8; 16384]);
static mut DF_STACK: Stack = Stack([0; 16384]);
static TSS: Once<TaskStateSegment> = Once::new();
static GDT: Once<GlobalDescriptorTable> = Once::new();
static IDT: Once<InterruptDescriptorTable> = Once::new();

pub(crate) fn init() {
    let tss = TSS.call_once(|| {
        let mut tss = TaskStateSegment::new();
        // SAFETY: only the double-fault entry uses this permanently reserved aligned storage.
        let bottom = unsafe { core::ptr::addr_of_mut!(DF_STACK.0) };
        tss.interrupt_stack_table[0] = VirtAddr::new(bottom as u64 + 16384);
        tss
    });
    let mut gdt = GlobalDescriptorTable::new();
    let code = gdt.append(Descriptor::kernel_code_segment());
    let task = gdt.append(Descriptor::tss_segment(tss));
    GDT.call_once(|| gdt).load();
    // SAFETY: code and task select live descriptors in the just-loaded static GDT.
    unsafe {
        CS::set_reg(code);
        load_tss(task);
    }
    IDT.call_once(|| {
        let mut idt = InterruptDescriptorTable::new();
        idt.breakpoint.set_handler_fn(breakpoint);
        idt.divide_error.set_handler_fn(divide);
        idt.page_fault.set_handler_fn(page);
        // SAFETY: IST slot 0 references the dedicated double-fault stack established above.
        unsafe {
            idt.double_fault.set_handler_fn(double).set_stack_index(0);
        }
        idt[TIMER].set_handler_fn(timer);
        idt[KEY].set_handler_fn(key);
        idt[0x80].set_handler_fn(crate::clock::interrupt);
        idt
    })
    .load();
    // SAFETY: interrupts are disabled; these ports are the PC PIC and PIT. Enable only IRQ0/1.
    unsafe {
        let mut pics = PICS.lock();
        pics.initialize();
        pics.write_masks(0xfc, 0xff);
        Port::<u8>::new(0x43).write(0x36);
        let mut channel = Port::<u8>::new(0x40);
        let divisor = 11932u16.to_le_bytes();
        channel.write(divisor[0]);
        channel.write(divisor[1]);
    }
}
pub fn ticks() -> u64 {
    CLOCK.load(Ordering::Relaxed)
}
extern "x86-interrupt" fn breakpoint(_: InterruptStackFrame) {
    crate::log!("INT3 handled\n");
}
fn fatal(name: &str, frame: InterruptStackFrame, code: u64) -> ! {
    x86_64::instructions::interrupts::disable();
    crate::log!(
        "FATAL {} rip={:?} code={:#x}\n",
        name,
        frame.instruction_pointer,
        code
    );
    loop {
        hlt();
    }
}
extern "x86-interrupt" fn divide(f: InterruptStackFrame) {
    fatal("divide", f, 0)
}
extern "x86-interrupt" fn page(mut f: InterruptStackFrame, e: PageFaultErrorCode) {
    if crate::jit::recover(&mut f, e) {
        return;
    }
    crate::log!(
        "page fault CR2={:?} {:?}\n",
        x86_64::registers::control::Cr2::read(),
        e
    );
    fatal("page fault", f, e.bits())
}
extern "x86-interrupt" fn double(f: InterruptStackFrame, e: u64) -> ! {
    fatal("double fault", f, e)
}
fn eoi(vector: u8) {
    // SAFETY: called after servicing the corresponding active PIC interrupt.
    unsafe {
        PICS.lock().notify_end_of_interrupt(vector);
    }
}
extern "x86-interrupt" fn timer(_: InterruptStackFrame) {
    CLOCK.fetch_add(1, Ordering::Relaxed);
    eoi(TIMER);
}
extern "x86-interrupt" fn key(_: InterruptStackFrame) {
    // SAFETY: IRQ1 signals a pending keyboard byte at the PC controller data port.
    let scan = unsafe { Port::<u8>::new(0x60).read() };
    let mut kb = KEYBOARD.lock();
    if let Ok(Some(event)) = kb.add_byte(scan) {
        if let Some(DecodedKey::Unicode(ch)) = kb.process_keyevent(event) {
            if ch.is_ascii() {
                let mut q = INPUT.lock();
                let next = q.write.wrapping_add(1);
                if next != q.read {
                    let i = q.write as usize;
                    q.bytes[i] = ch as u8;
                    q.write = next;
                }
            }
        }
    }
    eoi(KEY);
}
