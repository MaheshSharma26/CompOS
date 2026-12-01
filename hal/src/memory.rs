use bootloader::{bootinfo::MemoryRegionType, BootInfo};
use linked_list_allocator::LockedHeap;
use x86_64::{
    registers::control::Cr3,
    structures::paging::{
        FrameAllocator, Mapper, OffsetPageTable, Page, PageTable, PageTableFlags, PhysFrame,
        Size4KiB,
    },
    PhysAddr, VirtAddr,
};

#[global_allocator]
static HEAP: LockedHeap = LockedHeap::empty();
const BASE: u64 = 0x4444_4444_0000;
const SIZE: usize = 4 * 1024 * 1024;

pub fn usage() -> (usize, usize) {
    (HEAP.lock().used(), SIZE)
}

struct Frames<I>(I);
// SAFETY: the private constructor below supplies only disjoint usable frames, consuming each once.
unsafe impl<I: Iterator<Item = PhysFrame>> FrameAllocator<Size4KiB> for Frames<I> {
    fn allocate_frame(&mut self) -> Option<PhysFrame> {
        self.0.next()
    }
}

pub(crate) fn init(info: &'static BootInfo) {
    crate::jit::enable_protection();
    // One entire usable huge-page block is reserved so its bootloader alias can be removed.
    let pool = info
        .memory_map
        .iter()
        .filter(|r| r.region_type == MemoryRegionType::Usable)
        .find_map(|r| {
            let base = (r.range.start_addr().max(16 << 20) + 0x1fffff) & !0x1fffff;
            (base + 0x200000 <= r.range.end_addr()).then_some(base)
        })
        .expect("no aligned usable 2 MiB JIT arena");
    let offset = VirtAddr::new(info.physical_memory_offset);
    let table_addr = offset + Cr3::read().0.start_address().as_u64();
    let mut frames = Frames(
        info.memory_map
            .iter()
            .filter(|r| r.region_type == MemoryRegionType::Usable)
            .flat_map(|r| (r.range.start_addr()..r.range.end_addr()).step_by(4096))
            .filter(|a| !(pool..pool + 0x200000).contains(a))
            .map(|addr| PhysFrame::containing_address(PhysAddr::new(addr))),
    );
    {
        // SAFETY: CR3 names the active L4 table, the bootloader maps all RAM at offset,
        // and this single-core boot routine has exclusive access to those page tables.
        let mut mapper =
            unsafe { OffsetPageTable::new(&mut *table_addr.as_mut_ptr::<PageTable>(), offset) };
        for addr in (BASE..BASE + SIZE as u64).step_by(4096) {
            let page = Page::<Size4KiB>::containing_address(VirtAddr::new(addr));
            let frame = frames.allocate_frame().expect("out of physical frames");
            let flags =
                PageTableFlags::PRESENT | PageTableFlags::WRITABLE | PageTableFlags::NO_EXECUTE;
            // SAFETY: this virtual range is reserved for the heap and each backing frame is fresh.
            unsafe {
                mapper
                    .map_to(page, frame, flags, &mut frames)
                    .expect("heap mapping")
                    .flush();
            }
        }
        // SAFETY: the entire aligned interval is now writable and exclusively owned by the allocator.
        unsafe {
            HEAP.lock().init(BASE as *mut u8, SIZE);
        }
        crate::jit::init(pool, offset, &mut mapper, &mut frames);
    }
    crate::boot_wx::harden(offset, pool, &mut frames);
}
