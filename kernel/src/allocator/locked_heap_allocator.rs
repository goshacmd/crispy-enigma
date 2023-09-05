use crate::spinlock::{Spinlock, SpinlockGuard};

pub struct LockedHeapAllocator<A> {
    inner: Spinlock<A>,
}
impl<A> LockedHeapAllocator<A> {
    pub const fn empty(inner_allocator: A) -> Self {
        LockedHeapAllocator {
            inner: Spinlock::new(inner_allocator, "heap allocator"),
        }
    }

    pub fn lock(&self) -> SpinlockGuard<'_, A> {
        self.inner.lock()
    }
}
