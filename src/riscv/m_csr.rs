#![allow(unused)]

use bit_field::BitField;
use core::arch::asm;

/// Machine hart ID
#[inline]
pub unsafe fn mhartid() -> u64 {
    let mut v;
    unsafe {
        asm!("csrr {v}, mhartid", v = out(reg) v);
    }
    return v;
}

/// Machine previous privilege mode
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MPP {
    Machine = 0b10,
    Supervisor = 0b01,
    User = 0b00,
}

/// Supervisor previous privilege mode
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SPP {
    Supervisor = 0b1,
    User = 0b0,
}

// TODO: better mstatus reading & setting helpers
#[derive(Clone, Copy, Debug)]
pub struct Mstatus {
    bits: u64,
}

impl Mstatus {
    /// supervisor interrupts enabled
    #[inline]
    pub fn sie(&self) -> bool {
        self.bits.get_bit(1)
    }

    /// set supervisor interrupts enabled
    #[inline]
    pub fn set_sie(&self, enabled: bool) -> Mstatus {
        let mut new_bits = 0 + self.bits;
        new_bits.set_bit(1, enabled);
        Mstatus { bits: new_bits }
    }

    /// machine interrupts enabled
    #[inline]
    pub fn mie(&self) -> bool {
        self.bits.get_bit(3)
    }

    /// set machine interrupts enabled
    #[inline]
    pub fn set_mie(&self, enabled: bool) -> Mstatus {
        let mut new_bits = 0 + self.bits;
        new_bits.set_bit(3, enabled);
        Mstatus { bits: new_bits }
    }

    /// supervisor previous interrupts enabled
    #[inline]
    pub fn spie(&self) -> bool {
        self.bits.get_bit(5)
    }

    /// set supervisor previous interrupts enabled
    #[inline]
    pub fn set_spie(&self, enabled: bool) -> Mstatus {
        let mut new_bits = 0 + self.bits;
        new_bits.set_bit(5, enabled);
        Mstatus { bits: new_bits }
    }

    /// machine previous interrupts enabled
    #[inline]
    pub fn mpie(&self) -> bool {
        self.bits.get_bit(7)
    }

    /// set machine previous interrupts enabled
    #[inline]
    pub fn set_mpie(&self, enabled: bool) -> Mstatus {
        let mut new_bits = 0 + self.bits;
        new_bits.set_bit(7, enabled);
        Mstatus { bits: new_bits }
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
    pub fn set_spp(&self, spp: SPP) -> Mstatus {
        let mut new_bits = 0 + self.bits;
        new_bits.set_bit(
            8,
            match spp {
                SPP::Supervisor => true,
                SPP::User => false,
            },
        );
        Mstatus { bits: new_bits }
    }

    /// machine previous privilege mode
    #[inline]
    pub fn mpp(&self) -> MPP {
        match self.bits.get_bits(11..13) {
            0b00 => MPP::User,
            0b01 => MPP::Supervisor,
            0b11 => MPP::Machine,
            _ => unreachable!(),
        }
    }

    /// set machine previous privilege mode
    #[inline]
    pub fn set_mpp(&self, mpp: MPP) -> Mstatus {
        let mut new_bits = 0 + self.bits;
        new_bits.set_bits(
            11..13,
            match mpp {
                MPP::User => 0b00,
                MPP::Supervisor => 0b01,
                MPP::Machine => 0b11,
            },
        );
        Mstatus { bits: new_bits }
    }
}

#[inline]
pub unsafe fn mstatus() -> Mstatus {
    let mut v;
    unsafe {
        asm!("csrr {v}, mstatus", v = out(reg) v);
    }
    return Mstatus { bits: v };
}
#[inline]
pub unsafe fn set_mstatus(mstatus: Mstatus) {
    unsafe {
        asm!("csrw mstatus, {in}", in = in(reg) mstatus.bits);
    }
}

// // TODO: csrrsi & csrrci (depends on asm_const rust feature)
// // pub unsafe fn set_mstatus_mask(bits: u64) {
// //   unsafe {
// //   }
// // }
// // pub unsafe fn unset_mstatus_mask(bits: u64) {
// //   unsafe {
// //   }
// // }

#[derive(Copy, Clone, Debug)]
pub struct Tvec {
    bits: u64,
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum TrapMode {
    Direct = 0b00,
    Vectored = 0b01,
}

impl Tvec {
    // address needs to be 4-aligned
    #[inline]
    pub fn new(mode: TrapMode, address: u64) -> Tvec {
        let mode_bits = match mode {
            TrapMode::Direct => 0b00,
            TrapMode::Vectored => 0b01,
        };
        Tvec {
            bits: address | mode_bits,
        }
    }

    #[inline]
    pub fn from_bits(bits: u64) -> Tvec {
        Tvec { bits }
    }

    #[inline]
    pub fn bits(&self) -> u64 {
        self.bits
    }

    #[inline]
    pub fn address(&self) -> u64 {
        self.bits - (self.bits & 0b11)
    }

    #[inline]
    pub fn trap_mode(&self) -> TrapMode {
        let mode = self.bits & 0b11;
        match mode {
            0b00 => TrapMode::Direct,
            0b01 => TrapMode::Vectored,
            _ => unreachable!(),
        }
    }
}

/// machine trap vector
#[inline]
pub unsafe fn mtvec() -> Tvec {
    let v: u64;
    unsafe {
        asm!("csrr {v}, mtvec", v = out(reg) v);
    }
    return Tvec { bits: v };
}
#[inline]
pub unsafe fn set_mtvec(mtvec: Tvec) {
    let addr = mtvec.bits;
    unsafe {
        asm!("csrw mtvec, {addr}", addr = in(reg) addr);
    }
}

#[derive(Copy, Clone, Debug)]
pub struct Minterrupts {
    bits: u16,
}

impl Minterrupts {
    #[inline]
    pub fn all() -> Minterrupts {
        Minterrupts {
            bits: 0b1111111111111111,
        }
    }

    #[inline]
    pub fn supervisor_soft(&self) -> bool {
        self.bits.get_bit(1)
    }

    #[inline]
    pub fn set_supervisor_soft(&self, v: bool) -> Minterrupts {
        let mut new_bits = 0 + self.bits;
        new_bits.set_bit(1, v);
        Minterrupts { bits: new_bits }
    }

    #[inline]
    pub fn machine_soft(&self) -> bool {
        self.bits.get_bit(3)
    }

    #[inline]
    pub fn set_machine_soft(&self, v: bool) -> Minterrupts {
        let mut new_bits = 0 + self.bits;
        new_bits.set_bit(3, v);
        Minterrupts { bits: new_bits }
    }

    #[inline]
    pub fn supervisor_timer(&self) -> bool {
        self.bits.get_bit(5)
    }

    #[inline]
    pub fn set_supervisor_timer(&self, v: bool) -> Minterrupts {
        let mut new_bits = 0 + self.bits;
        new_bits.set_bit(5, v);
        Minterrupts { bits: new_bits }
    }

    #[inline]
    pub fn machine_timer(&self) -> bool {
        self.bits.get_bit(7)
    }

    #[inline]
    pub fn set_machine_timer(&self, v: bool) -> Minterrupts {
        let mut new_bits = 0 + self.bits;
        new_bits.set_bit(7, v);
        Minterrupts { bits: new_bits }
    }

    #[inline]
    pub fn supervisor_external(&self) -> bool {
        self.bits.get_bit(9)
    }

    #[inline]
    pub fn set_supervisor_external(&self, v: bool) -> Minterrupts {
        let mut new_bits = 0 + self.bits;
        new_bits.set_bit(9, v);
        Minterrupts { bits: new_bits }
    }

    #[inline]
    pub fn machine_external(&self) -> bool {
        self.bits.get_bit(11)
    }

    #[inline]
    pub fn set_machine_external(&self, v: bool) -> Minterrupts {
        let mut new_bits = 0 + self.bits;
        new_bits.set_bit(11, v);
        Minterrupts { bits: new_bits }
    }
}

/// Machine exception delegation
#[inline]
pub unsafe fn set_medeleg(interrupts: Minterrupts) {
    unsafe {
        asm!("csrw medeleg, {interrupts}", interrupts = in(reg) interrupts.bits);
    }
}

/// Machine interrupt delegation
#[inline]
pub unsafe fn set_mideleg(interrupts: Minterrupts) {
    unsafe {
        asm!("csrw mideleg, {interrupts}", interrupts = in(reg) interrupts.bits);
    }
}

/// Machine interrupt-pending
#[inline]
pub unsafe fn mip() -> Minterrupts {
    let v: u16;
    unsafe {
        asm!("csrr {v}, mip", v = out(reg) v);
    }
    Minterrupts { bits: v }
}
#[inline]
pub unsafe fn set_mip(interrupts: Minterrupts) {
    unsafe {
        asm!("csrw mip, {interrupts}", interrupts = in(reg) interrupts.bits);
    }
}

/// Machine interrupt-enable
#[inline]
pub unsafe fn mie() -> Minterrupts {
    let v: u16;
    unsafe {
        asm!("csrr {v}, mie", v = out(reg) v);
    }
    Minterrupts { bits: v }
}
#[inline]
pub unsafe fn set_mie(interrupts: Minterrupts) {
    unsafe {
        asm!("csrw mie, {interrupts}", interrupts = in(reg) interrupts.bits);
    }
}

/// Machine scratch
#[inline]
pub unsafe fn mscratch() -> u64 {
    let v: u64;
    unsafe {
        asm!("csrr {v}, mscratch", v = out(reg) v);
    }
    return v;
}
#[inline]
pub unsafe fn set_mscratch(val: u64) {
    unsafe {
        asm!("csrw mscratch, {v}", v = in(reg) val);
    }
}

/// Machine exception program counter
#[inline]
pub unsafe fn mepc() -> u64 {
    let v: u64;
    unsafe {
        asm!("csrr {v}, mepc", v = out(reg) v);
    }
    return v;
}
#[inline]
pub unsafe fn set_mepc(addr: u64) {
    unsafe {
        asm!("csrw mepc, {addr}", addr = in(reg) addr);
    }
}
