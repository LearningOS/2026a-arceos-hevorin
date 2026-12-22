#![cfg_attr(feature = "axstd", no_std)]
#![cfg_attr(feature = "axstd", no_main)]
#![feature(asm_const)]
#![feature(riscv_ext_intrinsics)]

#[cfg(feature = "axstd")]
extern crate axstd as std;
extern crate alloc;
#[macro_use]
extern crate axlog;

mod task;
mod vcpu;
mod regs;
mod csrs;
mod sbi;
mod loader;

use vcpu::VmCpuRegisters;
use riscv::register::{scause, sstatus, stval};
use csrs::defs::hstatus;
use tock_registers::LocalRegisterCopy;
use csrs::{RiscvCsrTrait, CSR};
use vcpu::_run_guest;
use sbi::SbiMessage;
use loader::load_vm_image;
use axhal::mem::PhysAddr;
use crate::regs::GprIndex::{self, A0, A1};

const VM_ENTRY: usize = 0x8020_0000;

#[cfg_attr(feature = "axstd", no_mangle)]
fn main() {
    ax_println!("Hypervisor ...");

    // A new address space for vm.
    let mut uspace = axmm::new_user_aspace().unwrap();

    // Load vm binary file into address space.
    if let Err(e) = load_vm_image("/sbin/skernel2", &mut uspace) {
        panic!("Cannot load app! {:?}", e);
    }

    // Setup context to prepare to enter guest mode.
    let mut ctx = VmCpuRegisters::default();
    prepare_guest_context(&mut ctx);

    // Setup pagetable for 2nd address mapping.
    let ept_root = uspace.page_table_root();
    prepare_vm_pgtable(ept_root);

    // Kick off vm and wait for it to exit. `uspace` is threaded through so the
    // exit handler can read guest memory for instruction emulation.
    while !run_guest(&mut ctx, &uspace) {
    }

    ax_println!("Hypervisor ok!");
}

fn prepare_vm_pgtable(ept_root: PhysAddr) {
    let hgatp = 8usize << 60 | usize::from(ept_root) >> 12;
    unsafe {
        core::arch::asm!(
            "csrw hgatp, {hgatp}",
            hgatp = in(reg) hgatp,
        );
        core::arch::riscv64::hfence_gvma_all();
    }
}

fn run_guest(ctx: &mut VmCpuRegisters, uspace: &axmm::AddrSpace) -> bool {
    unsafe {
        _run_guest(ctx);
    }

    vmexit_handler(ctx, uspace)
}

#[allow(unreachable_code)]
fn vmexit_handler(ctx: &mut VmCpuRegisters, uspace: &axmm::AddrSpace) -> bool {
    use scause::{Exception, Trap};

    let scause = scause::read();
    match scause.cause() {
        Trap::Exception(Exception::VirtualSupervisorEnvCall) => {
            let sbi_msg = SbiMessage::from_regs(ctx.guest_regs.gprs.a_regs()).ok();
            ax_println!("VmExit Reason: VSuperEcall: {:?}", sbi_msg);
            if let Some(msg) = sbi_msg {
                match msg {
                    SbiMessage::Reset(_) => {
                        let a0 = ctx.guest_regs.gprs.reg(A0);
                        let a1 = ctx.guest_regs.gprs.reg(A1);
                        ax_println!("a0 = {:#x}, a1 = {:#x}", a0, a1);
                        assert_eq!(a0, 0x6688);
                        assert_eq!(a1, 0x1234);
                        ax_println!("Shutdown vm normally!");
                        return true;
                    },
                    _ => todo!(),
                }
            } else {
                panic!("bad sbi message! ");
            }
        },
        Trap::Exception(Exception::IllegalInstruction) => {
            // `mhartid` is a read-only machine-level CSR. A guest in VS mode is
            // expected to read it directly, but this QEMU/H configuration traps
            // instead, so the hypervisor has to emulate the read and hand the
            // guest a virtualised hart id.
            if emulate_mhartid(ctx, uspace) {
                return false; // re-enter the guest right after the instruction
            }
            panic!("Bad instruction: {:#x} sepc: {:#x}",
                stval::read(),
                ctx.guest_regs.sepc
            );
        },
        Trap::Exception(Exception::LoadGuestPageFault) => {
            panic!("LoadGuestPageFault: stval{:#x} sepc: {:#x}",
                stval::read(),
                ctx.guest_regs.sepc
            );
        },
        _ => {
            panic!(
                "Unhandled trap: {:?}, sepc: {:#x}, stval: {:#x}",
                scause.cause(),
                ctx.guest_regs.sepc,
                stval::read()
            );
        }
    }
    false
}

/// Virtual hart id reported to the guest in place of the real `mhartid`.
const GUEST_HART_ID: usize = 0x1234;

/// Emulates `csrr rd, mhartid` for the guest.
///
/// A VS-mode guest is allowed to read `mhartid`, but this configuration traps
/// with an illegal instruction instead. The trap is therefore handled here: the
/// faulting instruction is decoded from guest memory, the destination register
/// is filled with [`GUEST_HART_ID`], and `sepc` is advanced past the
/// instruction so that re-entering the guest continues after it.
///
/// Returns `true` if the instruction was recognised and emulated.
fn emulate_mhartid(ctx: &mut VmCpuRegisters, uspace: &axmm::AddrSpace) -> bool {
    const CSR_MHARTID: u32 = 0xf14;
    const OPCODE_SYSTEM: u32 = 0x73;
    const FUNCT3_CSRRS: u32 = 2;

    let pc = ctx.guest_regs.sepc;

    // Fetch the faulting instruction from the guest's own address space.
    let mut raw = [0u8; 4];
    if uspace.read(pc.into(), &mut raw).is_err() {
        return false;
    }
    let inst = u32::from_le_bytes(raw);

    let opcode = inst & 0x7f;
    let rd = ((inst >> 7) & 0x1f) as u32;
    let funct3 = (inst >> 12) & 0x7;
    let rs1 = ((inst >> 15) & 0x1f) as u32;
    let csr = (inst >> 20) & 0xfff;

    // Only the `csrr rd, mhartid` form (CSRRS with x0 source) is handled here.
    if opcode != OPCODE_SYSTEM || funct3 != FUNCT3_CSRRS || csr != CSR_MHARTID || rs1 != 0 {
        return false;
    }

    if let Some(idx) = GprIndex::from_raw(rd) {
        ctx.guest_regs.gprs.set_reg(idx, GUEST_HART_ID);
    }
    ax_println!("emulate mhartid -> {:#x}", GUEST_HART_ID);

    // Skip the 4-byte instruction so the guest resumes after it.
    ctx.guest_regs.sepc = pc + 4;
    true
}

fn prepare_guest_context(ctx: &mut VmCpuRegisters) {
    // Set hstatus
    let mut hstatus = LocalRegisterCopy::<usize, hstatus::Register>::new(
        riscv::register::hstatus::read().bits(),
    );
    // Set Guest bit in order to return to guest mode.
    hstatus.modify(hstatus::spv::Guest);
    // Set SPVP bit in order to accessing VS-mode memory from HS-mode.
    hstatus.modify(hstatus::spvp::Supervisor);
    CSR.hstatus.write_value(hstatus.get());
    ctx.guest_regs.hstatus = hstatus.get();

    // Set sstatus in guest mode.
    let mut sstatus = sstatus::read();
    sstatus.set_spp(sstatus::SPP::Supervisor);
    ctx.guest_regs.sstatus = sstatus.bits();
    // Return to entry to start vm.
    ctx.guest_regs.sepc = VM_ENTRY;
}
