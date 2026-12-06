use core::cell::UnsafeCell;
use core::mem::MaybeUninit;
use core::sync::atomic::{AtomicU8, Ordering};

use crate::arch::get_hartid;
use crate::exec::InterruptPauseGuard;
use crate::platform::QemuVirtMachine::HARTS;

/// Global values that are initialized once and supposed to always be present
pub struct Global<T: Sync> {
    init_err_msg: &'static str,
    get_err_msg: &'static str,
    // conceptually: Atomic(Uninit | Initializing | Initialized)
    // TODO: is there a better way to do this?
    state: AtomicU8,
    value: UnsafeCell<MaybeUninit<T>>,
}

impl<T: Sync> Global<T> {
    const STATE_UNINIT: u8 = 0;
    const STATE_INITIALIZING: u8 = 1;
    const STATE_INITIALIZED: u8 = 2;

    pub const fn new(init_err_msg: &'static str, get_err_msg: &'static str) -> Self {
        Global {
            init_err_msg,
            get_err_msg,
            state: AtomicU8::new(Self::STATE_UNINIT),
            value: UnsafeCell::new(MaybeUninit::uninit()),
        }
    }

    /// Panics if the global is already initialized
    pub fn init(&self, value: T) {
        if self
            .state
            .compare_exchange(
                Self::STATE_UNINIT,
                Self::STATE_INITIALIZING,
                Ordering::Relaxed,
                Ordering::Relaxed,
            )
            .is_err()
        {
            panic!("{}", self.init_err_msg)
        }

        unsafe {
            (*self.value.get()).write(value);
        }

        self.state.store(Self::STATE_INITIALIZED, Ordering::Release);
    }

    pub fn try_get(&self) -> Option<&T> {
        if self.state.load(Ordering::Acquire) == Self::STATE_INITIALIZED {
            Some(unsafe { (*self.value.get()).assume_init_ref() })
        } else {
            None
        }
    }

    /// Panics if the global is not initialized
    pub fn get(&self) -> &T {
        self.try_get().expect(self.get_err_msg)
    }
}
// Drop impl not needed
unsafe impl<T: Sync> Sync for Global<T> {}

/// Values that are local to hart
pub struct HartLocal<T> {
    values: [T; HARTS],
}
impl<T> HartLocal<T> {
    pub const fn _new_from_macro(vals: [T; HARTS]) -> Self {
        HartLocal { values: vals }
    }

    pub fn get<'a>(&'static self, _guard: &'a InterruptPauseGuard) -> &'a T {
        &self.values[get_hartid() as usize]
    }

    pub unsafe fn get_unchecked(&self) -> &T {
        &self.values[get_hartid() as usize]
    }
}
unsafe impl<T: Send> Sync for HartLocal<T> {}
// TODO: make this more flexible wrt `HARTS`/repetition/dynamically queried number of harts
macro_rules! hart_local {
    (static ref $N:ident : $T:ty = $e:expr;) => {
        static $N: $crate::share::HartLocal<$T> = $crate::share::HartLocal::_new_from_macro(
            [const { $e }; crate::platform::QemuVirtMachine::HARTS],
        );
    };
}
pub(crate) use hart_local;
