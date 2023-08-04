//! Simple spinlock implementation, one for each hart

use core::sync::atomic::{AtomicBool, Ordering};

use crate::kernel::get_hartid;
use crate::trap;

pub struct Spinlock {
    locked: AtomicBool,
    holding_hartid: Option<u8>,
}

impl Spinlock {
    pub const fn new() -> Spinlock {
        Spinlock {
            locked: AtomicBool::new(false),
            holding_hartid: None,
        }
    }

    fn is_holding(&self) -> bool {
        self.locked.load(Ordering::Relaxed) && self.holding_hartid == Some(get_hartid())
    }

    pub fn acquire(&mut self) {
        trap::pause_interrupts(); // to avoid deadlock, matched by `unpause_interrupts` in `release`

        if self.is_holding() {
            panic!("acquire: already holding");
        }

        while self
            .locked
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Acquire)
            != Ok(false)
        {}

        self.holding_hartid = Some(get_hartid());
    }

    pub fn release(&mut self) {
        if !self.is_holding() {
            panic!("release: not holding");
        }

        self.holding_hartid = None;

        self.locked.store(false, Ordering::Release);

        trap::unpause_interrupts(); // restore interrupts
    }

    // TODO: smth like lock.with_lock(|| { ... }), see how MutexGuard works for scope-based (Drop, etc) idea
}
