//! RISC-V specific

use core::arch::asm;

pub mod machine_entry;

pub const PAGE_SIZE: usize = 4096; // 4kb

/// Current hart ID. machine mode starter puts hartid into tp register, which this helper reads
#[inline]
pub fn get_hartid() -> u8 {
    let hartid: u8;
    unsafe { asm!("mv {0}, tp", out(reg) hartid) }
    hartid
}
