use core::sync::atomic::{AtomicUsize, Ordering};

#[repr(transparent)]
pub struct Ticks(usize);

pub struct Time;
impl Time {
    pub fn ticks() -> Ticks {
        Ticks(TICKS.load(Ordering::SeqCst))
    }
}

static TICKS: AtomicUsize = AtomicUsize::new(0);

pub fn record_tick_in_interrupt() {
    TICKS.fetch_add(1, Ordering::SeqCst);
}
