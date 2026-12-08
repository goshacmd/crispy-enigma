use core::marker::PhantomData;

use crate::memory::PhysicalAddress;
use crate::platform::QemuVirtMachine::resolve_mmio_addr;

/// Allows to get `MmioMut<S>` from `Mmio<T>` or `MmioMut<'_, T>` using `t.s` syntax
macro_rules! map_field {
    ($vol:ident.$place:ident) => {{
        unsafe { $vol.__map_mut_from_macro(|ptr| core::ptr::addr_of_mut!((*ptr).$place)) }
    }};
}

pub(crate) use map_field;

#[derive(Clone, Copy)]
#[repr(transparent)]
pub struct ReadOnly<T: MmioValue>(T);

#[derive(Clone, Copy)]
#[repr(transparent)]
pub struct WriteOnly<T: MmioValue>(T);

#[derive(Clone, Copy)]
#[repr(transparent)]
pub struct ReadWrite<T: MmioValue>(T);

pub trait VolatileReadable<T> {
    fn read(&mut self) -> T;
}

pub trait VolatileWritable<T> {
    fn write(&mut self, val: T);
}

pub unsafe trait MmioValue: Copy {}
unsafe impl MmioValue for u8 {}
unsafe impl MmioValue for u16 {}
unsafe impl MmioValue for u32 {}
unsafe impl MmioValue for u64 {}

pub struct Mmio<T> {
    addr: PhysicalAddress,
    _phantom: PhantomData<*mut T>,
}
impl<T> Mmio<T> {
    /// SAFETY: address must be properly aligned, point to valid mapped device, and exclusively used by this instance
    pub unsafe fn new(addr: PhysicalAddress) -> Self {
        assert!(addr.is_aligned(core::mem::align_of::<T>()));
        Mmio {
            addr,
            _phantom: PhantomData,
        }
    }

    pub unsafe fn __map_mut_from_macro<F, R>(&mut self, f: F) -> MmioMut<'_, R>
    where
        F: Fn(*mut T) -> *mut R,
    {
        let mapped_ptr = f(self.addr.as_byte_ptr_mut().cast::<T>());
        MmioMut::new(PhysicalAddress::new(mapped_ptr as usize))
    }

    fn as_ptr(&mut self) -> *mut T {
        resolve_mmio_addr(self.addr).as_byte_ptr_mut().cast::<T>()
    }
}

impl<T: MmioValue> VolatileReadable<T> for Mmio<ReadOnly<T>> {
    fn read(&mut self) -> T {
        unsafe { self.as_ptr().cast::<T>().read_volatile() }
    }
}

impl<T: MmioValue> VolatileWritable<T> for Mmio<WriteOnly<T>> {
    fn write(&mut self, val: T) {
        unsafe { self.as_ptr().cast::<T>().write_volatile(val) }
    }
}

impl<T: MmioValue> VolatileReadable<T> for Mmio<ReadWrite<T>> {
    fn read(&mut self) -> T {
        unsafe { self.as_ptr().cast::<T>().read_volatile() }
    }
}

impl<T: MmioValue> VolatileWritable<T> for Mmio<ReadWrite<T>> {
    fn write(&mut self, val: T) {
        unsafe { self.as_ptr().cast::<T>().write_volatile(val) }
    }
}

pub struct MmioMut<'a, T> {
    addr: PhysicalAddress,
    _phantom: PhantomData<&'a mut T>,
}
impl<'a, T> MmioMut<'a, T> {
    fn new(addr: PhysicalAddress) -> Self {
        MmioMut {
            addr,
            _phantom: PhantomData,
        }
    }

    pub unsafe fn __map_mut_from_macro<F, R>(&mut self, f: F) -> MmioMut<'_, R>
    where
        F: Fn(*mut T) -> *mut R,
    {
        let mapped_ptr = f(self.addr.as_byte_ptr_mut().cast::<T>());
        MmioMut::new(PhysicalAddress::new(mapped_ptr as usize))
    }

    fn as_ptr(&mut self) -> *mut T {
        resolve_mmio_addr(self.addr).as_byte_ptr_mut().cast::<T>()
    }
}

impl<'a, T: MmioValue> VolatileReadable<T> for MmioMut<'a, ReadOnly<T>> {
    fn read(&mut self) -> T {
        unsafe { self.as_ptr().cast::<T>().read_volatile() }
    }
}

impl<'a, T: MmioValue> VolatileWritable<T> for MmioMut<'a, WriteOnly<T>> {
    fn write(&mut self, val: T) {
        unsafe { self.as_ptr().cast::<T>().write_volatile(val) }
    }
}

impl<'a, T: MmioValue> VolatileReadable<T> for MmioMut<'a, ReadWrite<T>> {
    fn read(&mut self) -> T {
        unsafe { self.as_ptr().cast::<T>().read_volatile() }
    }
}

impl<'a, T: MmioValue> VolatileWritable<T> for MmioMut<'a, ReadWrite<T>> {
    fn write(&mut self, val: T) {
        unsafe { self.as_ptr().cast::<T>().write_volatile(val) }
    }
}
