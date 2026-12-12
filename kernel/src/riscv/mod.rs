#![allow(unused)]

use bit_field::BitField;
use core::arch::asm;

// TODO: #[inline] everything in all submodules

pub mod m_csr;
pub mod s_csr;

#[inline]
pub unsafe fn mret() -> ! {
    unsafe {
        asm!("mret", options(noreturn));
    }
}

/// Supervisor virtual memory fence
#[inline]
pub fn sfence_vma_all() {
    unsafe {
        asm!("sfence.vma zero, zero");
    }
}

/// Supervisor virtual memory fence
#[inline]
pub fn sfence_vma(asid: u64, addr: u64) {
    unsafe {
        asm!("sfence.vma {addr}, {asid}", addr = in(reg) addr, asid = in(reg) asid);
    }
}

#[inline]
pub unsafe fn sret() -> ! {
    unsafe {
        asm!("sret", options(noreturn));
    }
}

#[inline]
pub fn fence() {
    unsafe {
        asm!("fence");
    }
}

#[inline]
pub fn fence_i() {
    unsafe {
        asm!("fence.i");
    }
}
