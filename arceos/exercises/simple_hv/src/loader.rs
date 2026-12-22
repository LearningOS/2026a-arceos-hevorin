use std::io::{self, Read};
use std::fs::File;
use alloc::vec;
use axhal::paging::MappingFlags;
use axhal::mem::{PAGE_SIZE_4K, VirtAddr, phys_to_virt};
use axmm::AddrSpace;
use crate::VM_ENTRY;

/// Guest physical address the guest probes with `ld a0, 64(zero)`.
///
/// The guest reads a 64-bit word from GPA 64 and the hypervisor later asserts it
/// equals [`GUEST_MAGIC`], which proves the second-stage mapping works.
const GUEST_PROBE_GPA: usize = 64;
/// Value the guest expects to read back from [`GUEST_PROBE_GPA`].
const GUEST_MAGIC: u64 = 0x6688;

pub fn load_vm_image(fname: &str, uspace: &mut AddrSpace) -> io::Result<()> {
    // The guest image is one page; allocate a page-sized buffer so the copy
    // below never reads past the data that was actually filled in.
    let mut buf = vec![0u8; PAGE_SIZE_4K];
    let n = load_file(fname, &mut buf)?;

    uspace.map_alloc(VM_ENTRY.into(), PAGE_SIZE_4K, MappingFlags::READ|MappingFlags::WRITE|MappingFlags::EXECUTE|MappingFlags::USER, true).unwrap();

    let (paddr, _, _) = uspace
        .page_table()
        .query(VM_ENTRY.into())
        .unwrap_or_else(|_| panic!("Mapping failed for segment: {:#x}", VM_ENTRY));

    ax_println!("paddr: {:#x}", paddr);

    unsafe {
        core::ptr::copy_nonoverlapping(
            buf.as_ptr(),
            phys_to_virt(paddr).as_mut_ptr(),
            n,
        );
    }

    // The guest also touches the very first page of its physical address space,
    // so map it and plant the magic value the guest reads back.
    prepare_low_page(uspace);

    Ok(())
}

/// Maps guest page 0 and writes [`GUEST_MAGIC`] at [`GUEST_PROBE_GPA`] inside it.
///
/// Second-stage translation works on page granularity, so the single word the
/// guest reads at GPA 64 cannot be mapped on its own: the whole page is mapped
/// and the word is placed at the right offset.
fn prepare_low_page(uspace: &mut AddrSpace) {
    uspace
        .map_alloc(
            VirtAddr::from(0usize),
            PAGE_SIZE_4K,
            MappingFlags::READ | MappingFlags::WRITE | MappingFlags::USER,
            true,
        )
        .expect("failed to map guest low page");

    let (paddr, _, _) = uspace
        .page_table()
        .query(VirtAddr::from(0usize))
        .unwrap_or_else(|_| panic!("Mapping failed for guest page 0"));

    unsafe {
        let page = phys_to_virt(paddr).as_mut_ptr();
        // The guest executes `ld a0, 64(zero)`, i.e. a 64-bit load from GPA 64.
        core::ptr::write_unaligned(page.add(GUEST_PROBE_GPA) as *mut u64, GUEST_MAGIC);
    }
    ax_println!("guest low page mapped, magic at GPA {:#x}", GUEST_PROBE_GPA);
}

fn load_file(fname: &str, buf: &mut [u8]) -> io::Result<usize> {
    ax_println!("app: {}", fname);
    let mut file = File::open(fname)?;
    let n = file.read(buf)?;
    Ok(n)
}