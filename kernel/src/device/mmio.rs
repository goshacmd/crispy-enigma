use core::marker::PhantomData;

use crate::memory::PhysicalAddress;
use crate::platform::QemuVirtMachine::resolve_mmio_addr;

/// Allows to get `MmioPtr<S>` from `MmioPtr<T>` using `t.s` syntax
macro_rules! map_field {
    ($vol:ident.$place:ident) => {{
        $vol.map(|ptr| unsafe { core::ptr::addr_of_mut!((*ptr).$place) })
    }};
}

pub(crate) use map_field;

#[derive(Clone, Copy)]
#[repr(transparent)]
pub struct ReadOnly<T: Copy>(T);

#[derive(Clone, Copy)]
#[repr(transparent)]
pub struct WriteOnly<T: Copy>(T);

#[derive(Clone, Copy)]
#[repr(transparent)]
pub struct ReadWrite<T: Copy>(T);

pub trait VolatileReadable<T> {
    fn read(&self) -> T;
}

pub trait VolatileWritable<T> {
    fn write(&mut self, val: T);
}

pub struct MmioPtr<T>(PhysicalAddress, PhantomData<*mut T>);
impl<T> MmioPtr<T> {
    pub fn new(addr: PhysicalAddress) -> Self {
        MmioPtr(addr, PhantomData)
    }

    pub fn map<F, R>(&self, f: F) -> MmioPtr<R>
    where
        F: Fn(*mut T) -> *mut R,
    {
        let mapped_ptr = f(self.0.as_byte_ptr_mut().cast::<T>());
        MmioPtr(PhysicalAddress::new(mapped_ptr as usize), PhantomData)
    }

    fn as_ptr(&self) -> *mut T {
        resolve_mmio_addr(self.0).as_byte_ptr_mut().cast::<T>()
    }
}
impl<T> Copy for MmioPtr<T> {}
impl<T> Clone for MmioPtr<T> {
    fn clone(&self) -> Self {
        MmioPtr(self.0, PhantomData)
    }
}

impl<T: Copy> VolatileReadable<T> for MmioPtr<ReadOnly<T>> {
    fn read(&self) -> T {
        unsafe { self.as_ptr().cast::<T>().read_volatile() }
    }
}

impl<T: Copy> VolatileWritable<T> for MmioPtr<WriteOnly<T>> {
    fn write(&mut self, val: T) {
        unsafe { self.as_ptr().cast::<T>().write_volatile(val) }
    }
}

impl<T: Copy> VolatileReadable<T> for MmioPtr<ReadWrite<T>> {
    fn read(&self) -> T {
        unsafe { self.as_ptr().cast::<T>().read_volatile() }
    }
}

impl<T: Copy> VolatileWritable<T> for MmioPtr<ReadWrite<T>> {
    fn write(&mut self, val: T) {
        unsafe { self.as_ptr().cast::<T>().write_volatile(val) }
    }
}
