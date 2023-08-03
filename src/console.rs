//! Console IO via UART

// TODO: input

use crate::spinlock::Spinlock;
use crate::uart::Uart;
use core::fmt::{write, Write};
use core::mem::MaybeUninit;

#[must_use]
pub fn init(uart: &'static mut Uart) {
    let console = Console::new(uart);
    unsafe { CONSOLE_SINGLETON.write(console) };
}
static mut CONSOLE_SINGLETON: MaybeUninit<Console> = MaybeUninit::uninit();
pub fn get() -> &'static mut Console {
    unsafe { CONSOLE_SINGLETON.assume_init_mut() }
}

pub struct Console {
    uart: &'static mut Uart,
    lock: Spinlock,
}
impl Console {
    fn new(uart: &'static mut Uart) -> Console {
        Console {
            uart,
            lock: Spinlock::new(),
        }
    }

    fn puts_pre_locked(&self, s: &str) {
        self.uart.puts_sync(s);
    }
}
impl Write for Console {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        self.puts_pre_locked(s);
        Ok(())
    }

    fn write_fmt(&mut self, args: core::fmt::Arguments<'_>) -> core::fmt::Result {
        self.lock.acquire();
        let res = write(self, args);
        self.lock.release();
        return res;
    }
}
