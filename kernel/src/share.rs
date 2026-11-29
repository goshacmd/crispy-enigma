use core::cell::OnceCell;

use crate::arch::get_hartid;
use crate::platform::QemuVirtMachine::HARTS;

/// Global values that are initialized once and supposed to always be present
pub struct Global<T: Sync> {
    init_err_msg: &'static str,
    get_err_msg: &'static str,
    inner: OnceCell<T>,
}
impl<T: Sync> Global<T> {
    pub const fn new(init_err_msg: &'static str, get_err_msg: &'static str) -> Self {
        Global {
            init_err_msg,
            get_err_msg,
            inner: OnceCell::new(),
        }
    }

    /// Panics if the global is already initialized
    pub fn init(&self, value: T) {
        self.inner
            .set(value)
            .map_err(|_| ())
            .expect(self.init_err_msg)
    }

    /// Panics if the global is not initialized
    pub fn get(&self) -> &T {
        self.inner.get().expect(self.get_err_msg)
    }
}
unsafe impl<T: Sync> Sync for Global<T> {}

/// Values that are local to hart
pub struct HartLocal<T> {
    pub values: [T; HARTS], // only `pub` so that the macro will work
}
impl<T> HartLocal<T> {
    pub fn get(&self) -> &T {
        &self.values[get_hartid() as usize]
    }
}
unsafe impl<T> Sync for HartLocal<T> {}
// TODO: make this more flexible wrt `HARTS`/repetition/dynamically queried number of harts
macro_rules! hart_local {
    (static ref $N:ident : $T:ty = $e:expr;) => {
        static $N: $crate::share::HartLocal<$T> = $crate::share::HartLocal {
            values: [$e, $e, $e, $e],
        };
    };
}
pub(crate) use hart_local;
