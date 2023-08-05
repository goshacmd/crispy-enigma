use bit_field::BitField;
use core::fmt::LowerHex;
use core::ops::{Add, Sub};

use super::PAGE_SIZE;

/// A generic representation of a memory address.
/// Should only be used when using VirtualAddress and PhysicalAddress is not possible
#[repr(transparent)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Address(pub usize);
impl Address {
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
    pub fn align_down(&self, alignment: usize) -> Address {
        Address(self.0 - (self.0 % alignment))
    }

    #[inline]
    pub fn align_up(&self, alignment: usize) -> Address {
        Address(self.0 + (self.0 / alignment) + (self.0 % alignment))
    }

    #[inline]
    pub fn offset(&self, offset: usize) -> Address {
        Address(self.0 + offset)
    }

    #[inline]
    #[deprecated(note = "Avoid using this")]
    pub fn _as_usize(&self) -> usize {
        // TODO: REMOVE
        self.0
    }

    #[inline]
    #[deprecated(note = "Avoid using this")]
    pub fn _as_u64(&self) -> u64 {
        // TODO: REMOVE
        self.0 as u64
    }
}

impl Add for Address {
    type Output = Self;

    fn add(self, other: Self) -> Self {
        Self(self.0 + other.0)
    }
}

impl Sub for Address {
    type Output = usize;

    #[inline]
    fn sub(self, rhs: Self) -> Self::Output {
        self.0 - rhs.0
    }
}

impl LowerHex for Address {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        self.0.fmt(formatter)
    }
}

/// Physical page number
///
/// PPN value is `address << 12` (aka / 4096). A separate struct is used to give meaning and distinguish from Address, etc
#[derive(Copy, Clone, Debug)]
pub struct PPN(usize);
impl PPN {
    pub fn from_value(value: u64) -> PPN {
        PPN(value as usize)
    }

    pub fn from_address(addr: Address) -> PPN {
        if !addr.is_aligned(PAGE_SIZE) {
            panic!("cannoty construct a PPN from an unaligned address");
        }
        PPN(addr._as_usize() >> 12)
    }

    pub fn to_address(&self) -> Address {
        Address((self.0 << 12) as usize)
    }

    pub fn to_offset_address(&self, offset: u64) -> Address {
        self.to_address().offset(offset as usize)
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
pub struct PhysicalAddress(Address);
impl PhysicalAddress {
    pub fn new(addr: Address) -> PhysicalAddress {
        PhysicalAddress(addr)
    }

    pub fn from_ppn_and_offset(ppn: PPN, offset: u64) -> PhysicalAddress {
        PhysicalAddress(ppn.to_offset_address(offset))
    }

    #[inline]
    pub fn addr(&self) -> Address {
        self.0
    }

    #[inline]
    pub fn is_aligned(&self) -> bool {
        self.0.is_aligned(PAGE_SIZE)
    }

    /// Constructs a new address by adding N pages (`N*PAGE_SIZE`) to current address
    #[inline]
    pub fn offset_by(&self, page_offset: usize) -> PhysicalAddress {
        PhysicalAddress(self.0.offset(page_offset * PAGE_SIZE))
    }

    #[inline]
    fn bits(&self) -> u64 {
        self.0._as_u64()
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

/// Virtual page number
#[derive(Copy, Clone, Debug)]
pub struct VPN(usize);
impl VPN {
    pub fn from_value(virt_page_number: usize) -> VPN {
        VPN(virt_page_number)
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
pub struct VirtualAddress(Address);
impl VirtualAddress {
    pub fn new(addr: Address) -> VirtualAddress {
        VirtualAddress(addr)
    }

    #[inline]
    pub fn addr(&self) -> Address {
        self.0
    }

    #[inline]
    pub fn is_aligned(&self) -> bool {
        self.0.is_aligned(PAGE_SIZE)
    }

    /// Constructs a new address by adding N pages (`N*PAGE_SIZE`) to current address
    #[inline]
    pub fn offset_by(&self, page_offset: usize) -> VirtualAddress {
        VirtualAddress(self.0.offset(page_offset * PAGE_SIZE))
    }

    #[inline]
    fn bits(&self) -> u64 {
        self.0._as_u64()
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
