#![allow(unused)]

use bit_field::BitField;
use core::arch::asm;

pub use crate::riscv::m_csr::{SPP, Tvec};

// TODO: #[inline] _all_

#[derive(Clone, Copy, Debug)]
pub struct Sstatus {
    bits: u64,
}

impl Sstatus {
    /// supervisor interrupts
    #[inline]
    pub fn sie(&self) -> bool {
        self.bits.get_bit(1)
    }

    /// set supervisor interrupts
    #[inline]
    pub fn set_sie(&self, v: bool) -> Sstatus {
        let mut new_bits = 0 + self.bits;
        new_bits.set_bit(1, v);
        Sstatus { bits: new_bits }
    }

    /// supervisor previous interrupts enabled
    #[inline]
    pub fn spie(&self) -> bool {
        self.bits.get_bit(5)
    }

    /// set supervisor previous interrupts enabled
    #[inline]
    pub fn set_spie(&self, v: bool) -> Sstatus {
        let mut new_bits = 0 + self.bits;
        new_bits.set_bit(5, v);
        Sstatus { bits: new_bits }
    }

    /// supervisor previous privilege mode
    #[inline]
    pub fn spp(&self) -> SPP {
        match self.bits.get_bit(8) {
            true => SPP::Supervisor,
            false => SPP::User,
        }
    }

    /// set supervisor previous privilege mode
    #[inline]
    pub fn set_spp(&self, spp: SPP) -> Sstatus {
        let mut new_bits = 0 + self.bits;
        new_bits.set_bit(
            8,
            match spp {
                SPP::Supervisor => true,
                SPP::User => false,
            },
        );
        Sstatus { bits: new_bits }
    }
}

#[inline]
pub fn sstatus() -> Sstatus {
    let v: u64;
    unsafe {
        asm!("csrr {v}, sstatus", v = out(reg) v);
    }
    Sstatus { bits: v }
}
#[inline]
pub unsafe fn set_sstatus(sstatus: Sstatus) {
    unsafe {
        asm!("csrw sstatus, {v}", v = in(reg) sstatus.bits);
    }
}

#[inline]
pub unsafe fn enable_sstatus_sie() -> bool {
    let old: u64;
    unsafe {
        asm!("csrrsi {old}, sstatus, 2", old = out(reg) old);
    }
    (Sstatus { bits: old }).sie()
}

#[inline]
pub fn disable_sstatus_sie() -> bool {
    let old: u64;
    unsafe {
        asm!("csrrci {old}, sstatus, 2", old = out(reg) old);
    }
    (Sstatus { bits: old }).sie()
}

/// supervisor trap vector
#[inline]
pub fn stvec() -> Tvec {
    let v: u64;
    unsafe {
        asm!("csrr {v}, stvec", v = out(reg) v);
    }
    Tvec::from_bits(v)
}
#[inline]
pub unsafe fn set_stvec(stvec: Tvec) {
    let addr = stvec.bits();
    unsafe {
        asm!("csrw stvec, {addr}", addr = in(reg) addr);
    }
}

#[derive(Copy, Clone, Debug)]
pub struct Sinterrupts {
    bits: u16,
}

impl Sinterrupts {
    #[inline]
    pub fn all() -> Sinterrupts {
        Sinterrupts {
            bits: 0b1111111111111111,
        }
    }

    #[inline]
    pub fn supervisor_soft(&self) -> bool {
        self.bits.get_bit(1)
    }

    #[inline]
    pub fn set_supervisor_soft(&self, v: bool) -> Sinterrupts {
        let mut new_bits = 0 + self.bits;
        new_bits.set_bit(1, v);
        Sinterrupts { bits: new_bits }
    }

    #[inline]
    pub fn supervisor_timer(&self) -> bool {
        self.bits.get_bit(5)
    }

    #[inline]
    pub fn set_supervisor_timer(&self, v: bool) -> Sinterrupts {
        let mut new_bits = 0 + self.bits;
        new_bits.set_bit(5, v);
        Sinterrupts { bits: new_bits }
    }

    #[inline]
    pub fn supervisor_external(&self) -> bool {
        self.bits.get_bit(9)
    }

    #[inline]
    pub fn set_supervisor_external(&self, v: bool) -> Sinterrupts {
        let mut new_bits = 0 + self.bits;
        new_bits.set_bit(9, v);
        Sinterrupts { bits: new_bits }
    }
}

/// Supervisor interrupt-pending
#[inline]
pub fn sip() -> Sinterrupts {
    let v: u16;
    unsafe {
        asm!("csrr {v}, sip", v = out(reg) v);
    }
    Sinterrupts { bits: v }
}
#[inline]
pub fn set_sip(interrupts: Sinterrupts) {
    unsafe {
        asm!("csrw sip, {interrupts}", interrupts = in(reg) interrupts.bits);
    }
}

/// Supervisor interrupt-enable
#[inline]
pub fn sie() -> Sinterrupts {
    let v: u16;
    unsafe {
        asm!("csrr {v}, sie", v = out(reg) v);
    }
    Sinterrupts { bits: v }
}
#[inline]
pub fn set_sie(interrupts: Sinterrupts) {
    unsafe {
        asm!("csrw sie, {interrupts}", interrupts = in(reg) interrupts.bits);
    }
}

/// Supervisor exception program counter
#[inline]
pub fn sepc() -> u64 {
    let v: u64;
    unsafe {
        asm!("csrr {v}, sepc", v = out(reg) v);
    }
    v
}
#[inline]
pub fn set_sepc(addr: u64) {
    unsafe {
        asm!("csrw sepc, {addr}", addr = in(reg) addr);
    }
}

#[derive(Copy, Clone, Debug)]
pub struct Scause {
    bits: u64,
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum STrap {
    Interrupt(Interrupt),
    Exception(Exception),
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum Interrupt {
    UserSoft,
    SupervisorSoft,
    UserTimer,
    SupervisorTimer,
    UserExternal,
    SupervisorExternal,
    Unknown,
}
impl Interrupt {
    pub fn from(code: u64) -> Interrupt {
        match code {
            0 => Interrupt::UserSoft,
            1 => Interrupt::SupervisorSoft,
            4 => Interrupt::UserTimer,
            5 => Interrupt::SupervisorTimer,
            8 => Interrupt::UserExternal,
            9 => Interrupt::SupervisorExternal,
            _ => Interrupt::Unknown,
        }
    }
}

#[derive(Copy, Clone, Debug, Eq, PartialEq, PartialOrd, Ord)]
pub enum Exception {
    InstructionAddressMisaligned,
    InstructionAccessFault,
    IllegalInstruction,
    Breakpoint,
    LoadAddressMisaligned,
    LoadAccessFault,
    StoreAddressMisaligned,
    StoreAccessFault,
    UserEnvCall,
    SupervisorEnvCall,
    InstructionPageFault,
    LoadPageFault,
    StorePageFault,
    Unknown,
}
impl Exception {
    pub fn from(code: u64) -> Exception {
        match code {
            0 => Exception::InstructionAddressMisaligned,
            1 => Exception::InstructionAccessFault,
            2 => Exception::IllegalInstruction,
            3 => Exception::Breakpoint,
            4 => Exception::LoadAddressMisaligned,
            5 => Exception::LoadAccessFault,
            6 => Exception::StoreAddressMisaligned,
            7 => Exception::StoreAccessFault,
            8 => Exception::UserEnvCall,
            9 => Exception::SupervisorEnvCall,
            12 => Exception::InstructionPageFault,
            13 => Exception::LoadPageFault,
            15 => Exception::StorePageFault,
            _ => Exception::Unknown,
        }
    }
}

impl Scause {
    pub fn code(&self) -> u64 {
        let bit = 1 << (64 - 1);
        self.bits & !bit
    }

    pub fn is_interrupt(&self) -> bool {
        self.bits.get_bit(64 - 1)
    }

    pub fn is_exception(&self) -> bool {
        !self.is_interrupt()
    }

    pub fn trap(&self) -> STrap {
        if (self.is_interrupt()) {
            STrap::Interrupt(Interrupt::from(self.code()))
        } else {
            STrap::Exception(Exception::from(self.code()))
        }
    }
}

/// Supervisor cause
#[inline]
pub fn scause() -> Scause {
    let v: u64;
    unsafe {
        asm!("csrr {v}, scause", v = out(reg) v);
    }
    Scause { bits: v }
}

/// Supervisor trap value
#[inline]
pub fn stval() -> u64 {
    let v: u64;
    unsafe {
        asm!("csrr {v}, stval", v = out(reg) v);
    }
    v
}

#[derive(Copy, Clone, Debug)]
pub struct Satp {
    bits: u64,
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
pub enum SatpMode {
    /// no translation or protection
    Bare = 0,
    /// page-based 39-bit virtual addressing
    Sv39 = 8,
    /// page-based 48-bit virtual addressing
    Sv48 = 9,
    /// page-based 57-bit virtual addressing
    Sv57 = 10,
    /// page-based 64-bit virtual addressing
    Sv64 = 11,
}

impl Satp {
    #[inline]
    pub fn new(mode: SatpMode, asid: u64, ppn: u64) -> Satp {
        Satp { bits: 0 }.set_mode(mode).set_asid(asid).set_ppn(ppn)
    }

    #[inline]
    pub fn off() -> Satp {
        Satp { bits: 0 }
    }

    pub fn mode(&self) -> SatpMode {
        match self.bits.get_bits(60..64) {
            0 => SatpMode::Bare,
            8 => SatpMode::Sv39,
            9 => SatpMode::Sv48,
            10 => SatpMode::Sv57,
            11 => SatpMode::Sv64,
            _ => unreachable!(),
        }
    }

    pub fn set_mode(&self, mode: SatpMode) -> Satp {
        let mut new_bits = 0 + self.bits;
        new_bits.set_bits(
            60..64,
            match mode {
                SatpMode::Bare => 0,
                SatpMode::Sv39 => 8,
                SatpMode::Sv48 => 9,
                SatpMode::Sv57 => 10,
                SatpMode::Sv64 => 11,
            },
        );
        Satp { bits: new_bits }
    }

    /// Address space ID
    #[inline]
    pub fn asid(&self) -> u64 {
        self.bits.get_bits(44..60)
    }

    /// Set address space ID
    #[inline]
    pub fn set_asid(&self, asid: u64) -> Satp {
        let mut new_bits = 0 + self.bits;
        new_bits.set_bits(44..60, asid);
        Satp { bits: new_bits }
    }

    /// Physical page number
    #[inline]
    pub fn ppn(&self) -> u64 {
        self.bits.get_bits(0..44)
    }

    /// Set physical page number
    #[inline]
    pub fn set_ppn(&self, ppn: u64) -> Satp {
        let mut new_bits = 0 + self.bits;
        new_bits.set_bits(0..44, ppn);
        Satp { bits: new_bits }
    }
}

/// Supervisor address translation and protection
#[inline]
pub fn satp() -> Satp {
    let v: u64;
    unsafe {
        asm!("csrr {v}, satp", v = out(reg) v);
    }
    Satp { bits: v }
}
#[inline]
pub unsafe fn set_satp(satp: Satp) {
    unsafe {
        asm!("csrw satp, {v}", v = in(reg) satp.bits);
    }
}
