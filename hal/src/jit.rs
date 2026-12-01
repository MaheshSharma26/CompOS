use crate::log;
use crate::native::{NativeCode, Output, LOCALS};
use core::{
    arch::{global_asm, x86_64::__cpuid},
    sync::atomic::{AtomicU64, Ordering},
};
use spin::Mutex;
use x86_64::{
    registers::{
        control::{Cr0, Cr0Flags, Cr2, Cr3},
        model_specific::{Efer, EferFlags},
    },
    structures::{
        idt::{InterruptStackFrame, PageFaultErrorCode},
        paging::{
            FrameAllocator, Mapper, OffsetPageTable, Page, PageTable, PageTableFlags as F,
            PhysFrame, Size2MiB, Size4KiB,
        },
    },
    PhysAddr, VirtAddr,
};

pub(crate) fn enable_protection() {
    // SAFETY: CPUID is available in long mode. Extended leaf availability is checked first.
    let nx = unsafe {
        __cpuid(0x80000000).eax >= 0x80000001 && __cpuid(0x80000001).edx & (1 << 20) != 0
    };
    assert!(nx, "JIT requires NX support");
    // SAFETY: this is CPL0 boot on an NX-capable processor with valid long-mode tables.
    // Only NXE and supervisor write protection are set; all other bits are preserved.
    unsafe {
        Efer::update(|e| e.insert(EferFlags::NO_EXECUTE_ENABLE));
        Cr0::update(|c| c.insert(Cr0Flags::WRITE_PROTECT));
    }
    assert_eq!(protection_flags(), (true, true));
    log!("EFER.NXE=1 CR0.WP=1\n");
}
pub fn protection_flags() -> (bool, bool) {
    (
        Efer::read().contains(EferFlags::NO_EXECUTE_ENABLE),
        Cr0::read().contains(Cr0Flags::WRITE_PROTECT),
    )
}
struct Arena {
    base: u64,
    offset: VirtAddr,
    used: [bool; 512],
}
static ARENA: Mutex<Option<Arena>> = Mutex::new(None);
fn rw() -> F {
    F::PRESENT | F::WRITABLE | F::NO_EXECUTE
}
pub(crate) fn init(
    base: u64,
    offset: VirtAddr,
    mapper: &mut OffsetPageTable,
    frames: &mut impl FrameAllocator<Size4KiB>,
) {
    let addr = offset + base;
    // Remove the entire 2 MiB direct-map alias before claiming its first JIT frame.
    let huge = Page::<Size2MiB>::from_start_address(addr).unwrap();
    let (old, flush) = mapper.unmap(huge).expect("JIT direct-map leaf");
    flush.flush();
    assert_eq!(old.start_address().as_u64(), base);
    let page = Page::<Size4KiB>::from_start_address(addr).unwrap();
    let frame = PhysFrame::from_start_address(PhysAddr::new(base)).unwrap();
    // SAFETY: boot reserved the complete usable block exclusively, removed its alias and
    // excluded its frames from all other allocators. Seed a permanent L1 table outside it.
    unsafe {
        mapper.map_to(page, frame, rw(), frames).unwrap().flush();
    }
    mapper.unmap(page).unwrap().1.flush();
    *ARENA.lock() = Some(Arena {
        base,
        offset,
        used: [false; 512],
    });
}
impl Arena {
    fn mapper(&mut self) -> OffsetPageTable<'_> {
        let root = self.offset + Cr3::read().0.start_address().as_u64();
        // SAFETY: the arena mutex serializes every post-boot page-table change on the
        // single CPU. All table frames reside outside the reserved block in the direct map.
        unsafe { OffsetPageTable::new(&mut *root.as_mut_ptr::<PageTable>(), self.offset) }
    }
}
struct NoFrames;
// SAFETY: this allocator never yields a frame; the arena's page tables are already present.
unsafe impl FrameAllocator<Size4KiB> for NoFrames {
    fn allocate_frame(&mut self) -> Option<PhysFrame> {
        None
    }
}
struct Lease {
    page: Page<Size4KiB>,
    index: usize,
}
impl Drop for Lease {
    fn drop(&mut self) {
        let mut guard = ARENA.lock();
        let a = guard.as_mut().unwrap();
        let (frame, flush) = a.mapper().unmap(self.page).expect("live JIT lease");
        flush.flush();
        assert_eq!(
            frame.start_address().as_u64(),
            a.base + self.index as u64 * 4096
        );
        a.used[self.index] = false;
    }
}
pub fn active() -> usize {
    ARENA
        .lock()
        .as_ref()
        .unwrap()
        .used
        .iter()
        .filter(|x| **x)
        .count()
}

pub struct Writable(Lease);
pub struct Prepared(Lease);
pub struct Executable(Lease);
impl Writable {
    pub fn allocate() -> Result<Self, &'static str> {
        let mut guard = ARENA.lock();
        let a = guard.as_mut().unwrap();
        let index = a
            .used
            .iter()
            .position(|used| !*used)
            .ok_or("JIT arena full")?;
        let phys = a.base + index as u64 * 4096;
        let page = Page::from_start_address(a.offset + phys).unwrap();
        let frame = PhysFrame::from_start_address(PhysAddr::new(phys)).unwrap();
        // SAFETY: a free slot owns its frame and unique virtual range; no writable alias survives boot.
        unsafe {
            a.mapper()
                .map_to(page, frame, rw(), &mut NoFrames)
                .map_err(|_| "JIT mapping failed")?
                .flush();
            page.start_address()
                .as_mut_ptr::<u8>()
                .write_bytes(0xcc, 4096);
        }
        a.used[index] = true;
        Ok(Self(Lease { page, index }))
    }
    pub fn emit(self, code: &NativeCode) -> Prepared {
        let bytes = code.bytes();
        assert!(!bytes.is_empty() && bytes.len() <= 4096);
        // SAFETY: only verified native output is accepted. Its bounded slice does not alias
        // the freshly allocated RW/NX destination, owned exclusively by this lease.
        unsafe {
            core::ptr::copy_nonoverlapping(
                bytes.as_ptr(),
                self.0.page.start_address().as_mut_ptr(),
                bytes.len(),
            );
        }
        Prepared(self.0)
    }
}
impl Prepared {
    pub fn seal(self) -> Executable {
        let mut guard = ARENA.lock();
        // SAFETY: emission is finished, all writable views are gone, and this unique PTE is
        // changed directly from RW/NX to R/X. The returned flush invalidates its TLB entry.
        unsafe {
            guard
                .as_mut()
                .unwrap()
                .mapper()
                .update_flags(self.0.page, F::PRESENT)
                .unwrap()
                .flush();
        }
        Executable(self.0)
    }
}
impl Executable {
    pub fn execute(&self, out: &mut Output) -> u32 {
        let mut locals = [0i64; LOCALS];
        out.count = 0;
        type Entry = unsafe extern "sysv64" fn(*mut i64, *mut Output, u64) -> u32;
        // SAFETY: only the bounded verifier-backed SysV64 emitter constructs NativeCode.
        // Its slots and output writes fit the two live buffers, its branches stay in this
        // pinned RX page, and every exit restores the entry stack pointer before returning.
        unsafe {
            let entry: Entry = core::mem::transmute(self.0.page.start_address().as_u64() as usize);
            entry(locals.as_mut_ptr(), out, 1024)
        }
    }
}
// Both probes are leaf routines. The jump preserves the caller's return address, so
// the exact recovery RET works for either a store fault or an instruction-fetch fault.
global_asm!(
    ".text",
    ".global compos_wx_store",
    "compos_wx_store:",
    "mov byte ptr [rdi], 0xcc",
    "ret",
    ".global compos_wx_jump",
    "compos_wx_jump:",
    "jmp rdi",
    ".global compos_wx_resume",
    "compos_wx_resume:",
    "ret"
);
extern "sysv64" {
    fn compos_wx_store(addr: u64);
    fn compos_wx_jump(addr: u64);
    fn compos_wx_resume();
}
static EXPECT: AtomicU64 = AtomicU64::new(0);
static ADDRESS: AtomicU64 = AtomicU64::new(0);
pub(crate) fn recover(f: &mut InterruptStackFrame, error: PageFaultErrorCode) -> bool {
    let expected = EXPECT.load(Ordering::SeqCst);
    if expected == 0 || error.bits() != expected {
        return false;
    }
    let addr = ADDRESS.load(Ordering::SeqCst);
    let ip = if expected == 3 {
        compos_wx_store as usize as u64
    } else {
        addr
    };
    if Cr2::read().ok().map(|v| v.as_u64()) != Some(addr) || f.instruction_pointer.as_u64() != ip {
        return false;
    }
    EXPECT.store(0, Ordering::SeqCst);
    log!(
        "W^X {} fault address={:#x} error={:#x} {:?}\n",
        if expected == 3 {
            "sealed write"
        } else {
            "unsealed execute"
        },
        addr,
        error.bits(),
        error
    );
    // SAFETY: only our armed leaf probe can reach this site with the exact RIP, CR2
    // and supervisor error bits. Its stack still contains its normal call return address.
    unsafe {
        f.as_mut().update(|saved| {
            saved.instruction_pointer = VirtAddr::new(compos_wx_resume as usize as u64)
        });
    }
    true
}
pub fn test(which: &str) -> Result<(), &'static str> {
    let code = crate::native::lower(&[((), common::Op::Return)])?;
    let prepared = Writable::allocate()?.emit(&code);
    let addr = prepared.0.page.start_address().as_u64();
    let _sealed;
    let (bits, probe): (u64, unsafe extern "sysv64" fn(u64)) = match which {
        "write" => {
            _sealed = prepared.seal();
            (3, compos_wx_store)
        }
        "exec" => (17, compos_wx_jump),
        _ => return Err("use wxtest write or wxtest exec"),
    };
    ADDRESS.store(addr, Ordering::SeqCst);
    EXPECT.store(bits, Ordering::SeqCst);
    // SAFETY: the isolated test targets its own live page; the exact expected fault is
    // armed above. If fetch protection fails, the emitted empty function returns normally.
    unsafe {
        probe(addr);
    }
    if EXPECT.swap(0, Ordering::SeqCst) != 0 {
        return Err("W^X probe unexpectedly succeeded");
    }
    log!("PASS wxtest {} recovered\n", which);
    Ok(())
}
