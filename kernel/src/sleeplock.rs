use core::cell::UnsafeCell;
use core::future::Future;
use core::ops::{Deref, DerefMut};
use core::sync::atomic::{AtomicBool, Ordering};
use core::task::Waker;
use crossbeam::queue::ArrayQueue;

// TODO: currently only works in context of an async kernel task. should probably be extended to work in the context of kernel threads and user processes?
enum ExecutionContext {
    AsyncTask(*const Waker),
}

pub struct Sleeplock<T> {
    inner_data: UnsafeCell<T>,
    raw_lock: RawSleeplock,
}

impl<T> Sleeplock<T> {
    pub fn new(initial: T, name: &'static str) -> Self {
        Sleeplock {
            inner_data: UnsafeCell::new(initial),
            raw_lock: RawSleeplock::new(name),
        }
    }

    pub async fn lock<'a>(&'a self) -> SleeplockGuard<'a, T> {
        self.raw_lock.acquire().await;
        SleeplockGuard { lock: self }
    }

    fn _release(&self) {
        self.raw_lock.release()
    }
}

pub struct SleeplockGuard<'a, T> {
    lock: &'a Sleeplock<T>,
}

impl<'a, T> Drop for SleeplockGuard<'a, T> {
    fn drop(&mut self) {
        self.lock._release();
    }
}
impl<'a, T> Deref for SleeplockGuard<'a, T> {
    type Target = T;

    fn deref(&self) -> &Self::Target {
        unsafe { &*self.lock.inner_data.get() }
    }
}

impl<'a, T> DerefMut for SleeplockGuard<'a, T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        unsafe { &mut *self.lock.inner_data.get() }
    }
}

impl<T: core::fmt::Debug> core::fmt::Debug for SleeplockGuard<'_, T> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        core::fmt::Debug::fmt(&**self, f)
    }
}

impl<T: core::fmt::Display> core::fmt::Display for SleeplockGuard<'_, T> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        (**self).fmt(f)
    }
}

struct RawSleeplock {
    name: &'static str,
    locked: AtomicBool,
    sleeping_contexts: ArrayQueue<ExecutionContext>,
    // FIXME: is this actually needed?
    // pause_guard: Cell<Option<trap::InterruptPauseGuard>>,
}

impl RawSleeplock {
    fn new(name: &'static str) -> Self {
        RawSleeplock {
            name,
            locked: AtomicBool::new(false),
            // FIXME: a different size?
            sleeping_contexts: ArrayQueue::new(10),
        }
    }

    fn acquire<'a>(self: &'a Self) -> impl Future<Output = ()> + 'a {
        SleepLockFuture { raw_lock: self }
    }

    fn release(&self) {
        // TODO: wakeup!
        while let Some(to_wake) = self.sleeping_contexts.pop() {
            match to_wake {
                ExecutionContext::AsyncTask(waker_ptr) => {
                    let waker = unsafe { &*waker_ptr };
                    waker.wake_by_ref();
                }
            }
        }
        // FIXME: wakeups can get lost here
        self.locked.store(false, Ordering::Release)
    }
}

// TODO: ensure wakeups are not lost

struct SleepLockFuture<'a> {
    raw_lock: &'a RawSleeplock,
}
impl<'a> Future for SleepLockFuture<'a> {
    type Output = ();

    fn poll(
        self: core::pin::Pin<&mut Self>,
        cx: &mut core::task::Context<'_>,
    ) -> core::task::Poll<Self::Output> {
        if self
            .raw_lock
            .locked
            .compare_exchange(true, false, Ordering::Acquire, Ordering::Acquire)
            == Ok(true)
        {
            core::task::Poll::Ready(())
        } else {
            let waker = cx.waker() as *const _;
            let current_execution_context = ExecutionContext::AsyncTask(waker);
            self.raw_lock
                .sleeping_contexts
                .push(current_execution_context);
            core::task::Poll::Pending
        }
    }
}
