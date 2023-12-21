use core::future::Future;
use core::sync::atomic::{AtomicUsize, Ordering};
use core::task::{Context, Poll};
use futures_util::task::AtomicWaker;

use crate::arch::machine_entry::TICKS_PER_SEC;

#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Ticks(usize);

pub struct Time;
impl Time {
    pub fn ticks() -> Ticks {
        Ticks(TICKS.load(Ordering::SeqCst))
    }
}

fn secs_between_ticks(later: Ticks, earlier: Ticks) -> usize {
    (later.0 - earlier.0) / TICKS_PER_SEC
}

static TICKS: AtomicUsize = AtomicUsize::new(0);

pub fn record_tick_in_interrupt() {
    TICKS.fetch_add(1, Ordering::SeqCst);

    // TODO: smarter implementation that takes wait time into account?
    if let Some(waker) = TICK_WAKER.take() {
        waker.wake();
    }
}

static TICK_WAKER: AtomicWaker = AtomicWaker::new();

struct SleepFuture {
    secs: usize,
    ticks_at_start: Ticks,
}
impl Future for SleepFuture {
    type Output = ();

    fn poll(self: core::pin::Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let ticks_now = Time::ticks();
        let seconds = secs_between_ticks(ticks_now, self.ticks_at_start);
        if seconds >= self.secs {
            Poll::Ready(())
        } else {
            TICK_WAKER.register(cx.waker());
            Poll::Pending
        }
    }
}
pub fn sleep(secs: usize) -> impl Future<Output = ()> {
    SleepFuture {
        secs,
        ticks_at_start: Time::ticks(),
    }
}
