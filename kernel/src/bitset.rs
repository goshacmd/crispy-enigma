use bit_field::BitField;
use num_traits::{PrimInt, Unsigned};

pub trait BitSet {
    type Bits: PrimInt + Unsigned + BitField + core::ops::BitAnd<Self::Bits, Output = Self::Bits>;
    type BitEnum: Into<usize> + core::fmt::Debug;

    fn bits(&self) -> &Self::Bits;
    fn bits_mut(&mut self) -> &mut Self::Bits;

    #[inline]
    fn has(&self, bit: Self::BitEnum) -> bool {
        self.bits().get_bit(bit.into())
    }

    #[inline]
    fn set(&mut self, bit: Self::BitEnum, val: bool) {
        self.bits_mut().set_bit(bit.into(), val);
    }

    #[inline]
    fn add(mut self, bit: Self::BitEnum) -> Self
    where
        Self: Sized,
    {
        self.set(bit, true);
        self
    }

    #[inline]
    fn disable(&mut self, disabled_bitset: Self)
    where
        Self: Sized,
    {
        *self.bits_mut() = *self.bits() & !*disabled_bitset.bits()
    }
}
