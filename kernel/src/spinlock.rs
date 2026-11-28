//! Simple spinlock implementation, one for each hart

use core::cell::{Cell, UnsafeCell};
use core::ops::{Deref, DerefMut};
use core::sync::atomic::{AtomicBool, AtomicU8, Ordering};

use crate::arch::get_hartid;
use crate::trap;

pub struct Spinlock<T> {
    inner_data: UnsafeCell<T>,
    raw_lock: RawSpinlock,
}
impl<T> Spinlock<T> {
    pub const fn new(initial: T, name: &'static str) -> Self {
        Spinlock {
            inner_data: UnsafeCell::new(initial),
            raw_lock: RawSpinlock::new(name),
        }
    }

    pub fn lock(&self) -> SpinlockGuard<'_, T> {
        self.raw_lock.acquire();
        SpinlockGuard { lock: self }
    }

    pub fn try_lock(&self) -> Option<SpinlockGuard<'_, T>> {
        if self.raw_lock.try_acquire() {
            Some(SpinlockGuard { lock: self })
        } else {
            None
        }
    }

    fn _release(&self) {
        self.raw_lock.release();
    }

    // TODO: a better approach for this? anyway, meant to only be used in e.g. panic handlers
    pub fn _dangerous_get(&self) -> &mut T {
        unsafe { &mut *self.inner_data.get() }
    }
}
unsafe impl<T> Sync for Spinlock<T> {}

pub struct SpinlockGuard<'a, T> {
    lock: &'a Spinlock<T>,
}

impl<'a, T> Drop for SpinlockGuard<'a, T> {
    fn drop(&mut self) {
        self.lock._release()
    }
}

impl<'a, T> Deref for SpinlockGuard<'a, T> {
    type Target = T;

    fn deref(&self) -> &Self::Target {
        unsafe { &*self.lock.inner_data.get() }
    }
}

impl<'a, T> DerefMut for SpinlockGuard<'a, T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        unsafe { &mut *self.lock.inner_data.get() }
    }
}

impl<T: core::fmt::Debug> core::fmt::Debug for SpinlockGuard<'_, T> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        core::fmt::Debug::fmt(&**self, f)
    }
}

impl<T: core::fmt::Display> core::fmt::Display for SpinlockGuard<'_, T> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        (**self).fmt(f)
    }
}

struct AtomicOptionalHartId {
    inner: AtomicU8,
}

impl AtomicOptionalHartId {
    const NO_HART: u8 = u8::MAX;

    const fn new() -> Self {
        AtomicOptionalHartId {
            inner: AtomicU8::new(Self::NO_HART),
        }
    }

    fn is_hart(&self, hartid: u8) -> bool {
        self.inner.load(Ordering::Relaxed) == hartid
    }

    fn store(&self, hartid: u8) {
        self.inner.store(hartid, Ordering::Relaxed);
    }

    fn clear(&self) {
        self.inner.store(Self::NO_HART, Ordering::Relaxed);
    }
}

// TODO: make private
struct RawSpinlock {
    name: &'static str,
    locked: AtomicBool,
    holding_hartid: AtomicOptionalHartId,
    pause_guard: Cell<Option<trap::InterruptPauseGuard>>,
}

impl RawSpinlock {
    const fn new(name: &'static str) -> Self {
        RawSpinlock {
            name,
            locked: AtomicBool::new(false),
            holding_hartid: AtomicOptionalHartId::new(),
            pause_guard: Cell::new(None),
        }
    }

    fn is_holding(&self) -> bool {
        self.locked.load(Ordering::Relaxed) && self.holding_hartid.is_hart(get_hartid())
    }

    pub fn try_acquire(&self) -> bool {
        let pause_guard = trap::pause_interrupts(); // to avoid deadlock, matched by `unpause_interrupts` in `release`

        if self.is_holding() {
            panic!(
                "acquire: already holding '{}', (hart {})",
                self.name,
                get_hartid()
            );
        }

        if self
            .locked
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Acquire)
            == Ok(false)
        {
            self.holding_hartid.store(get_hartid());
            self.pause_guard.set(Some(pause_guard));
            true
        } else {
            drop(pause_guard);
            false
        }
    }

    pub fn acquire(&self) {
        let pause_guard = trap::pause_interrupts(); // to avoid deadlock, matched by `unpause_interrupts` in `release`

        if self.is_holding() {
            panic!(
                "acquire: already holding '{}', (hart {})",
                self.name,
                get_hartid()
            );
        }

        while self
            .locked
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Acquire)
            != Ok(false)
        {}

        self.holding_hartid.store(get_hartid());
        self.pause_guard.set(Some(pause_guard));
    }

    pub fn release(&self) {
        if !self.is_holding() {
            panic!("release: not holding");
        }

        self.holding_hartid.clear();
        let pause_guard = self.pause_guard.take();

        self.locked.store(false, Ordering::Release);
        drop(pause_guard); // restore interrupts
    }

    // TODO: smth like lock.with_lock(|| { ... }), see how MutexGuard works for scope-based (Drop, etc) idea
}
