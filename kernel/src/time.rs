use core::sync::atomic::{AtomicUsize, Ordering};

#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Ticks(usize);

pub struct Time;
impl Time {
    pub fn ticks() -> Ticks {
        Ticks(TICKS.load(Ordering::SeqCst))
    }
}

const TICKS_PER_SEC: usize = 10;
pub fn secs_between_ticks(later: Ticks, earlier: Ticks) -> usize {
    (later.0 - earlier.0) / TICKS_PER_SEC
}

static TICKS: AtomicUsize = AtomicUsize::new(0);

pub fn record_tick_in_interrupt() {
    TICKS.fetch_add(1, Ordering::SeqCst);
}
