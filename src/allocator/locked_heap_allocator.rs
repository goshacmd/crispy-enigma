use core::alloc::GlobalAlloc;

use crate::{memory::PhysicalAddress, spinlock::Spinlock};

pub trait InitableAllocator {
    fn init(&mut self, heap_start: PhysicalAddress, heap_end: PhysicalAddress);
}

pub struct LockedHeapAllocator<A>
where
    A: InitableAllocator,
    // GlobalAlloc is expected to be defined on `Spinlock<A>` instead of just `A` because
    // GlobalAlloc methods expect an immutable reference to `self`
    Spinlock<A>: GlobalAlloc,
{
    inner: Spinlock<A>,
}
impl<A> LockedHeapAllocator<A>
where
    A: InitableAllocator,
    Spinlock<A>: GlobalAlloc,
{
    pub const fn empty(inner_allocator: A) -> Self {
        LockedHeapAllocator {
            inner: Spinlock::new(inner_allocator),
        }
    }

    pub fn init(&self, heap_start: PhysicalAddress, heap_end: PhysicalAddress) {
        self.inner.lock().init(heap_start, heap_end)
    }
}

unsafe impl<A> GlobalAlloc for LockedHeapAllocator<A>
where
    A: InitableAllocator,
    Spinlock<A>: GlobalAlloc,
{
    unsafe fn alloc(&self, layout: core::alloc::Layout) -> *mut u8 {
        println!("global allocating");
        self.inner.alloc(layout)
    }

    unsafe fn alloc_zeroed(&self, layout: core::alloc::Layout) -> *mut u8 {
        println!("global allocating zero");
        self.inner.alloc_zeroed(layout)
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: core::alloc::Layout) {
        println!("global deallocating");
        self.inner.dealloc(ptr, layout);
    }

    unsafe fn realloc(
        &self,
        ptr: *mut u8,
        layout: core::alloc::Layout,
        new_size: usize,
    ) -> *mut u8 {
        println!("global reallocating");
        self.inner.realloc(ptr, layout, new_size)
    }
}
