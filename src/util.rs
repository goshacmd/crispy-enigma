use core::fmt::LowerHex;
use core::ops::{Add, Sub};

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
