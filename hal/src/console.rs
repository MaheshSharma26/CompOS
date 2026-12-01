use core::fmt::{self, Write};
use spin::{Mutex, Once};
use uart_16550::SerialPort;
use x86_64::instructions::interrupts;

struct Console {
    serial: SerialPort,
    base: usize,
    row: usize,
    col: usize,
}
static CONSOLE: Once<Mutex<Console>> = Once::new();

pub(crate) fn init(offset: u64) {
    // SAFETY: the PC machine provides COM1 at 0x3f8. This console owns it exclusively.
    let mut serial = unsafe { SerialPort::new(0x3f8) };
    serial.init();
    let c = Console {
        serial,
        base: offset as usize + 0xb8000,
        row: 0,
        col: 0,
    };
    for i in 0..2000 {
        c.put(i, 0x0720);
    }
    CONSOLE.call_once(|| Mutex::new(c));
}
impl Console {
    fn put(&self, index: usize, value: u16) {
        assert!(index < 2000);
        // SAFETY: the bootloader direct map covers VGA text memory; all indices are in the 80x25 buffer.
        unsafe {
            (self.base as *mut u16).add(index).write_volatile(value);
        }
    }
    fn newline(&mut self) {
        self.col = 0;
        if self.row < 24 {
            self.row += 1;
            return;
        }
        for i in 0..1920 {
            // SAFETY: i+80 is in the mapped VGA buffer and volatile access preserves MMIO semantics.
            let v = unsafe { (self.base as *const u16).add(i + 80).read_volatile() };
            self.put(i, v);
        }
        for i in 1920..2000 {
            self.put(i, 0x0720);
        }
    }
}
impl Write for Console {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for b in s.bytes() {
            if b == b'\n' {
                self.serial.send(b'\r');
            }
            self.serial.send(b);
            match b {
                b'\n' => self.newline(),
                8 => {
                    self.col = self.col.saturating_sub(1);
                    self.put(self.row * 80 + self.col, 0x0720);
                }
                32..=126 => {
                    if self.col == 80 {
                        self.newline();
                    }
                    self.put(self.row * 80 + self.col, 0x0700 | b as u16);
                    self.col += 1;
                }
                _ => {}
            }
        }
        Ok(())
    }
}
pub fn print(args: fmt::Arguments<'_>) {
    interrupts::without_interrupts(|| {
        if let Some(c) = CONSOLE.get() {
            let _ = c.lock().write_fmt(args);
        }
    });
}
pub fn read_serial() -> Option<u8> {
    CONSOLE.get()?.lock().serial.try_receive().ok()
}
pub fn clear() {
    if let Some(console) = CONSOLE.get() {
        let mut c = console.lock();
        for i in 0..2000 {
            c.put(i, 0x0720);
        }
        c.row = 0;
        c.col = 0;
        for &byte in b"\x1b[2J\x1b[H" {
            c.serial.send(byte);
        }
    }
}
pub fn draw(cell: common::VgaCell) {
    let (x, y, color) = cell.coordinates();
    if let Some(console) = CONSOLE.get() {
        console
            .lock()
            .put(y as usize * 80 + x as usize, (color as u16) << 8 | 0x20);
    }
}
#[macro_export]
macro_rules! log { ($($arg:tt)*) => { $crate::console::print(format_args!($($arg)*)) }; }
