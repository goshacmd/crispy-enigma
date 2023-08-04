//! Console IO via UART

// TODO: input

use crate::spinlock::Spinlock;
use crate::uart::{Uart, UartReceiver};
use core::fmt::{write, Write};
use core::mem::MaybeUninit;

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

    /// Suitable for kernel use as it does not use interrupts
    fn puts_sync_prelocked(&self, s: &str) {
        self.uart.puts_sync(s);
    }
}
const BACKSPACE_IN: char = 127 as char;
const BACKSPACE_OUT: char = 8 as char;
const NEWLINE_1: char = 10 as char;
const NEWLINE_2: char = 13 as char;
impl UartReceiver for Console {
    fn receive_uart_char(&mut self, ch: char) {
        // FIXME: do something other than echo
        match ch {
            BACKSPACE_IN | BACKSPACE_OUT => print!("{} {}", BACKSPACE_OUT, BACKSPACE_OUT),
            // newline
            NEWLINE_1 | NEWLINE_2 => print!("\n"),
            _ => print!("{}", ch),
        }
    }
}
impl Write for Console {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        // TODO: this won't be pre-locked if using non-fmt flow
        // can add (another) lock here when we have a lock primitive that allows the same hart to nest acquire calls
        // another, simpler alternative, is to wrap the entire console object into a mutex/lock, which would ensure it can only be used by one consumer at a time
        self.puts_sync_prelocked(s);
        Ok(())
    }

    fn write_fmt(&mut self, args: core::fmt::Arguments<'_>) -> core::fmt::Result {
        self.lock.acquire();
        let res = write(self, args);
        self.lock.release();
        return res;
    }
}
