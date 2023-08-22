//! RISC-V PLIC (Platform Level Interrupt Controller) handling
//! See https://github.com/riscv/riscv-plic-spec/blob/master/riscv-plic.adoc
//! See SiFive Freedom Unleashed manual https://sifive.cdn.prismic.io/sifive%2F834354f0-08e6-423c-bf1f-0cb58ef14061_fu540-c000-v1.0.pdf

use bit_field::BitField;

use crate::kernel::get_hartid;
use crate::memory::PhysicalAddress;
use crate::platform::QemuVirtMachine::{resolve_mmio_addr, PLIC, PLIC_UART0_ID, PLIC_VIRTIO0_ID};

const PRIORITY_REG: usize = 0x0; // set priority of particular interrupt source
const PENDING_REG: usize = 0x1000; // has list of interrupts that have been triggered
const ENABLE_REG: usize = 0x2000; // enable/disable interrupt sources
const THRESHOLD_REG: usize = 0x0020_0000; // set threshold that an interrupt must meet before being triggered
const CLAIM_REG: usize = 0x0020_0004; // (read) returns the next interrupt, in priority order
const COMPLETE_REG: usize = 0x0020_0004; // (write) completes handling of a particular interrupt

// TODO: right now, this only supports devices 1-10, this should be extended to support more

pub fn init_hart() {
    enable(PLIC_UART0_ID);
    set_device_priority(PLIC_UART0_ID, Priority::Prio1);
    enable(PLIC_VIRTIO0_ID);
    set_device_priority(PLIC_VIRTIO0_ID, Priority::Prio1);
    // 0 will catch interrupts of all priorities
    set_hart_threshold(Threshold::Tsh0);
}

type DeviceId = u32;
type Reg = *mut u32;

/// Enable a given interrupt ID for current hart in supervisor mode
fn enable(id: DeviceId) {
    let hartid = get_hartid();
    let reg = enable_reg_for_hart(hartid, Mode::Supervisor);
    unsafe {
        // the register is a bit set where bit index = device id
        let mut bitset = reg.read_volatile();
        bitset.set_bit(id as usize, true);
        reg.write_volatile(bitset);
    }
}

/// Set a given interrupt to a given priority
fn set_device_priority(id: DeviceId, priority: Priority) {
    let reg = priority_reg_for_device(id);
    unsafe { reg.write_volatile(priority as u32) }
}

/// Set interrupt threshold for current hart in supervisor mode
fn set_hart_threshold(threshold: Threshold) {
    let hartid = get_hartid();
    let reg = hart_threshold_reg(hartid, Mode::Supervisor);
    unsafe { reg.write_volatile(threshold as u32) }
}

/// Ask PLIC for the next interrupt that should be served by current hart in supervisor mode; PLIC will make this decision based on priorities
pub fn next() -> Option<DeviceId> {
    let hartid = get_hartid();
    let reg = hart_claim_complete_reg(hartid, Mode::Supervisor);
    unsafe {
        let claim_number = reg.read_volatile();
        // 0 means there are no interrupts to handle
        if claim_number == 0 {
            None
        } else {
            Some(claim_number)
        }
    }
}

/// Tell PLIC that we've served this interrupt on current hart in supervisor mode
pub fn complete(claim_id: DeviceId) {
    let hartid = get_hartid();
    let reg = hart_claim_complete_reg(hartid, Mode::Supervisor);
    unsafe { reg.write_volatile(claim_id) };
}

fn enable_reg_for_hart(hartid: u8, mode: Mode) -> Reg {
    let context_num = get_context_num_for_hart_and_mode(hartid, mode);
    let addr = PLIC
        .offset_by(ENABLE_REG)
        .offset_by(0x80 * context_num as usize);
    reg_ptr(addr)
}

fn priority_reg_for_device(id: DeviceId) -> Reg {
    let addr = PLIC.offset_by(4 * id as usize);
    reg_ptr(addr)
}

fn hart_threshold_reg(hartid: u8, mode: Mode) -> Reg {
    let context_num = get_context_num_for_hart_and_mode(hartid, mode);
    let addr = PLIC
        .offset_by(THRESHOLD_REG)
        .offset_by(0x1000 * context_num as usize);
    reg_ptr(addr)
}

fn hart_claim_complete_reg(hartid: u8, mode: Mode) -> Reg {
    let context_num = get_context_num_for_hart_and_mode(hartid, mode);
    let addr = PLIC
        .offset_by(CLAIM_REG)
        .offset_by(0x1000 * context_num as usize);
    reg_ptr(addr)
}

/// 7 is highest priority, 0 is lowest
enum Priority {
    /// essentially disables
    Prio0 = 0,
    Prio1 = 1,
    Prio2 = 2,
    Prio3 = 3,
    Prio4 = 4,
    Prio5 = 5,
    Prio6 = 6,
    Prio7 = 7,
}

/// 0 allows all interrupts, 7 masks all interrupts
enum Threshold {
    /// allow all
    Tsh0 = 0,
    Tsh1 = 1,
    Tsh2 = 2,
    Tsh3 = 3,
    Tsh4 = 4,
    Tsh5 = 5,
    Tsh6 = 6,
    /// ignore all
    Tsh7 = 7,
}

enum Mode {
    Machine,
    Supervisor,
}

/// Context numbers are generally assigned as follows
/// M-mode - even numbered: hart 0 -> ctx 0, hart 1 -> ctx 2, ...
/// S-mode - odd numbered: hart 0 -> ctx 1, hart 2 -> ctx 3, ...
#[inline]
fn get_context_num_for_hart_and_mode(hartid: u8, mode: Mode) -> u32 {
    match mode {
        Mode::Machine => (hartid * 2) as u32,
        Mode::Supervisor => (1 + hartid * 2) as u32,
    }
}

#[inline]
/// All PLIC registers are 32 bit
fn reg_ptr(reg_addr: PhysicalAddress) -> Reg {
    resolve_mmio_addr(reg_addr).as_byte_ptr_mut().cast::<u32>()
}
