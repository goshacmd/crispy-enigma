use alloc::{collections::BTreeMap, vec::Vec};
use core::future::Future;
use core::ops::Add;
use core::sync::atomic::{AtomicUsize, Ordering};
use core::task::{Context, Poll, Waker};

use crate::arch::machine_entry::TICKS_PER_SEC;
use crate::spinlock::Spinlock;

static TICKS: AtomicUsize = AtomicUsize::new(0);

pub fn record_tick_in_interrupt() {
    TICKS.fetch_add(1, Ordering::SeqCst);

    sleep_reactor();
}

#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Instant(usize);
impl Instant {
    pub fn now() -> Self {
        Instant(TICKS.load(Ordering::SeqCst))
    }
}

impl Add<Duration> for Instant {
    type Output = Instant;

    fn add(self, rhs: Duration) -> Self::Output {
        Instant(self.0 + rhs.0)
    }
}

#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Duration(usize);
impl Duration {
    pub fn from_secs(secs: usize) -> Self {
        Duration(secs * TICKS_PER_SEC)
    }

    pub fn from_millis(ms: usize) -> Self {
        let ticks_per_ms = TICKS_PER_SEC as f32;
        let ticks = ms as f32 * ticks_per_ms;
        Duration(ticks as usize)
    }
}

// TODO: restructure to require less allocations
static WAKE_TIMES: Spinlock<BTreeMap<Instant, Vec<Waker>>> =
    Spinlock::new(BTreeMap::new(), "WAKE_TIMES");

fn sleep_reactor() {
    let mut wake_times = WAKE_TIMES.lock();
    while let Some(entry) = wake_times.first_entry() {
        if *entry.key() <= Instant::now() {
            entry.remove().into_iter().for_each(Waker::wake);
        } else {
            break;
        }
    }
}

struct SleepFuture {
    end: Instant,
}
impl Future for SleepFuture {
    type Output = ();

    fn poll(self: core::pin::Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        if Instant::now() >= self.end {
            Poll::Ready(())
        } else {
            let mut wake_times = WAKE_TIMES.lock();
            let wakers_vec = wake_times.entry(self.end).or_default();
            wakers_vec.push(cx.waker().clone());
            Poll::Pending
        }
    }
}
pub fn sleep(duration: Duration) -> impl Future<Output = ()> {
    SleepFuture {
        end: Instant::now() + duration,
    }
}
