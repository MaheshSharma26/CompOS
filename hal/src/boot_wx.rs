//! Tighten the BIOS loader's initial mappings once we are executing kernel text.
use alloc::vec::Vec;
use x86_64::{
    instructions::tlb,
    registers::control::Cr3,
    structures::paging::{
        page_table::PageTableEntry, FrameAllocator, PageTable, PageTableFlags as F, Size4KiB,
    },
    PhysAddr, VirtAddr,
};

struct Leaf {
    table: u64,
    slot: usize,
    va: VirtAddr,
    phys: u64,
    size: u64,
    flags: F,
}
fn walk(offset: VirtAddr, table: u64, level: u32, prefix: u64, visit: &mut impl FnMut(Leaf)) {
    for slot in 0..512 {
        // SAFETY: root comes from CR3 and all children are present direct-mapped table
        // frames. Snapshot one aligned entry before the callback may change that entry.
        let entry = unsafe {
            (offset + table)
                .as_ptr::<PageTableEntry>()
                .add(slot)
                .read_volatile()
        };
        let flags = entry.flags();
        if !flags.contains(F::PRESENT) {
            continue;
        }
        let shift = 12 + 9 * (level - 1);
        let va = prefix | ((slot as u64) << shift);
        let phys = entry.addr().as_u64();
        if level == 1 || flags.contains(F::HUGE_PAGE) {
            visit(Leaf {
                table,
                slot,
                va: VirtAddr::new_truncate(va),
                phys,
                size: 1u64 << shift,
                flags,
            });
        } else {
            assert_ne!(
                phys,
                Cr3::read().0.start_address().as_u64(),
                "unexpected recursive mapping"
            );
            walk(offset, phys, level - 1, va, visit);
        }
    }
}
fn overlaps(start: u64, size: u64, exec: &[(u64, u64)]) -> bool {
    exec.iter().any(|&(lo, hi)| start < hi && lo < start + size)
}
pub fn harden(offset: VirtAddr, pool: u64, frames: &mut impl FrameAllocator<Size4KiB>) {
    let root = Cr3::read().0.start_address().as_u64();
    let mut ranges = Vec::new();
    walk(offset, root, 4, 0, &mut |l| {
        if !l.flags.intersects(F::WRITABLE | F::NO_EXECUTE) {
            ranges.push((l.phys, l.phys + l.size));
        }
    });
    ranges.sort_unstable();
    let mut exec: Vec<(u64, u64)> = Vec::new();
    for (lo, hi) in ranges {
        if let Some(last) = exec.last_mut() {
            if lo <= last.1 {
                last.1 = last.1.max(hi);
                continue;
            }
        }
        exec.push((lo, hi));
    }
    walk(offset, root, 4, 0, &mut |leaf| {
        assert!(
            !overlaps(leaf.phys, leaf.size, &[(pool, pool + 0x200000)]),
            "JIT frame alias"
        );
        if !leaf.flags.contains(F::WRITABLE) {
            return;
        }
        let protect = overlaps(leaf.phys, leaf.size, &exec);
        if !protect && leaf.flags.contains(F::NO_EXECUTE) {
            return;
        }
        // SAFETY: collection finished before mutation. This naturally aligned entry belongs
        // to a live table, uniquely modified here with interrupts disabled and no mapper borrow.
        let entry = unsafe {
            &mut *((offset + leaf.table)
                .as_mut_ptr::<PageTableEntry>()
                .add(leaf.slot))
        };
        let flags = leaf.flags | F::NO_EXECUTE;
        if protect && leaf.size > 4096 {
            assert_eq!(leaf.size, 1 << 21, "unexpected loader huge page size");
            let frame = frames.allocate_frame().expect("W^X alias table");
            let table = (offset + frame.start_address().as_u64()).as_mut_ptr::<PageTable>();
            // SAFETY: this free frame belongs exclusively to the new table. Populate all
            // 512 entries before publishing the parent, preserving the physical data map.
            unsafe {
                table.write(PageTable::new());
            }
            // SAFETY: the freshly initialized table is private until the parent is replaced.
            let table = unsafe { &mut *table };
            for (i, child) in table.iter_mut().enumerate() {
                let addr = leaf.phys + 4096 * i as u64;
                let mut f = flags - F::HUGE_PAGE;
                if overlaps(addr, 4096, &exec) {
                    f.remove(F::WRITABLE);
                }
                child.set_addr(PhysAddr::new(addr), f);
            }
            entry.set_addr(
                frame.start_address(),
                F::PRESENT | F::WRITABLE | F::NO_EXECUTE,
            );
        } else {
            entry.set_flags(if protect { flags - F::WRITABLE } else { flags });
        }
        if leaf.flags.contains(F::GLOBAL) {
            tlb::flush(leaf.va);
        }
    });
    tlb::flush_all();
    walk(offset, root, 4, 0, &mut |l| {
        assert!(
            !l.flags.contains(F::WRITABLE)
                || (l.flags.contains(F::NO_EXECUTE) && !overlaps(l.phys, l.size, &exec))
        )
    });
    crate::log!("PASS boot W^X mapping and executable-alias audit\n");
}
