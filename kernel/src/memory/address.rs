use bit_field::BitField;
use core::fmt::LowerHex;
use core::ops::{Add, Sub};

use crate::arch::PAGE_SIZE;

// TODO: find a way to share common functionality of virtual and physical addresses
// TODO: audit methods exposed on each to make sure they make sense to expose (as in, don't encourage irresponsible use)

/// Physical page number
///
/// PPN value is `address << 12` (aka / 4096). A separate struct is used to give meaning and distinguish from Address, etc
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct PPN(usize);
impl PPN {
    pub fn from_value(value: u64) -> PPN {
        PPN(value as usize)
    }

    pub fn from_address(addr: PhysicalAddress) -> PPN {
        if !addr.is_aligned(PAGE_SIZE) {
            panic!("cannoty construct a PPN from an unaligned address");
        }
        PPN(addr.as_usize() >> 12)
    }

    pub fn offset_by(&self, offset: usize) -> PPN {
        PPN(self.0 + offset)
    }

    pub fn to_address(&self) -> PhysicalAddress {
        PhysicalAddress(self.0 << 12)
    }

    pub fn to_offset_address(&self, offset: u64) -> PhysicalAddress {
        self.to_address().offset_by(offset as usize)
    }

    pub fn to_page_start_ptr(&self) -> *mut u8 {
        self.to_address().as_byte_ptr_mut()
    }

    pub fn value(&self) -> u64 {
        self.0 as u64
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
/// Represents a physical address, prefer over `Address` whenever possible
// actually only 56-bit long on RISC-V
pub struct PhysicalAddress(usize);
impl PhysicalAddress {
    pub const fn new(addr: usize) -> PhysicalAddress {
        PhysicalAddress(addr)
    }

    pub fn from_ppn_and_offset(ppn: PPN, offset: u64) -> PhysicalAddress {
        ppn.to_offset_address(offset)
    }

    #[inline]
    pub fn is_page_aligned(&self) -> bool {
        self.is_aligned(PAGE_SIZE)
    }

    #[inline]
    pub fn offset_by(&self, offset: usize) -> PhysicalAddress {
        PhysicalAddress(self.0 + offset)
    }

    #[inline]
    pub fn as_byte_ptr_mut(&self) -> *mut u8 {
        self.0 as *mut u8
    }

    #[inline]
    pub fn as_u64_ptr_mut(&self) -> *mut u64 {
        self.0 as *mut u64
    }

    #[inline]
    pub fn is_aligned(&self, alignment: usize) -> bool {
        self.0 % alignment == 0
    }

    #[inline]
    pub fn align_down(&self, alignment: usize) -> PhysicalAddress {
        PhysicalAddress(self.0 - (self.0 % alignment))
    }

    #[inline]
    pub fn align_up(&self, alignment: usize) -> PhysicalAddress {
        PhysicalAddress(self.0 + (self.0 / alignment) + (self.0 % alignment))
    }

    #[inline]
    pub const fn as_usize(&self) -> usize {
        // TODO: REMOVE
        self.0
    }

    #[inline]
    pub fn as_u64(&self) -> u64 {
        // TODO: REMOVE
        self.0 as u64
    }

    #[inline]
    fn bits(&self) -> u64 {
        self.as_u64()
    }

    #[inline]
    pub fn offset(&self) -> u64 {
        self.bits().get_bits(0..12)
    }

    #[inline]
    pub fn ppn(&self) -> PPN {
        PPN(self.bits().get_bits(12..56) as usize)
    }
}

impl Add for PhysicalAddress {
    type Output = Self;

    fn add(self, other: Self) -> Self {
        Self(self.0 + other.0)
    }
}

impl Sub for PhysicalAddress {
    type Output = usize;

    #[inline]
    fn sub(self, rhs: Self) -> Self::Output {
        self.0 - rhs.0
    }
}

impl LowerHex for PhysicalAddress {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        self.0.fmt(formatter)
    }
}

/// Virtual page number
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct VPN(usize);
impl VPN {
    pub fn from_value(virt_page_number: usize) -> VPN {
        VPN(virt_page_number)
    }

    pub fn from_address(addr: VirtualAddress) -> VPN {
        if !addr.is_aligned(PAGE_SIZE) {
            panic!("cannoty construct a VPN from an unaligned address");
        }
        VPN(addr.as_usize() >> 12)
    }

    #[inline]
    pub fn to_address(&self) -> VirtualAddress {
        VirtualAddress::new(self.0 << 12)
    }

    #[inline]
    pub fn offset_by(&self, offset: usize) -> VPN {
        VPN(self.0 + offset)
    }

    #[inline]
    pub fn neg_offset_by(&self, offset: usize) -> VPN {
        VPN(self.0 - offset)
    }

    pub fn prev(&self) -> VPN {
        self.neg_offset_by(1)
    }

    #[inline]
    fn bits(&self) -> u64 {
        self.0 as u64
    }

    #[inline]
    pub fn index0(&self) -> u64 {
        self.bits().get_bits(0..9)
    }

    #[inline]
    pub fn index1(&self) -> u64 {
        self.bits().get_bits(9..18)
    }

    #[inline]
    pub fn index2(&self) -> u64 {
        self.bits().get_bits(18..27)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
/// Represents a virtual address, prefer over `Address` whenever possible
// actually 39-bit long on RISC-V
pub struct VirtualAddress(usize);
impl VirtualAddress {
    pub const fn new(addr: usize) -> VirtualAddress {
        VirtualAddress(addr)
    }

    #[inline]
    pub fn as_byte_ptr_mut(&self) -> *mut u8 {
        self.0 as *mut u8
    }

    #[inline]
    pub fn as_u64_ptr_mut(&self) -> *mut u64 {
        self.0 as *mut u64
    }

    #[inline]
    pub fn is_aligned(&self, alignment: usize) -> bool {
        self.0 % alignment == 0
    }

    #[inline]
    pub fn align_down(&self, alignment: usize) -> VirtualAddress {
        VirtualAddress(self.0 - (self.0 % alignment))
    }

    #[inline]
    pub fn align_up(&self, alignment: usize) -> VirtualAddress {
        VirtualAddress(self.0 + (self.0 / alignment) + (self.0 % alignment))
    }

    #[inline]
    pub fn offset_by(&self, offset: usize) -> VirtualAddress {
        VirtualAddress(self.0 + offset)
    }

    #[inline]
    pub const fn as_usize(&self) -> usize {
        // TODO: REMOVE
        self.0
    }

    #[inline]
    pub fn as_u64(&self) -> u64 {
        // TODO: REMOVE
        self.0 as u64
    }

    #[inline]
    pub fn is_page_aligned(&self) -> bool {
        self.is_aligned(PAGE_SIZE)
    }

    #[inline]
    fn bits(&self) -> u64 {
        self.as_u64()
    }

    #[inline]
    pub fn offset(&self) -> u64 {
        self.bits().get_bits(0..12)
    }

    #[inline]
    pub fn vpn(&self) -> VPN {
        VPN::from_value(self.bits().get_bits(12..39) as usize)
    }
}

impl Add for VirtualAddress {
    type Output = Self;

    fn add(self, other: Self) -> Self {
        Self(self.0 + other.0)
    }
}

impl Sub for VirtualAddress {
    type Output = usize;

    #[inline]
    fn sub(self, rhs: Self) -> Self::Output {
        self.0 - rhs.0
    }
}

impl LowerHex for VirtualAddress {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        self.0.fmt(formatter)
    }
}
