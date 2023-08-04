//! Console IO via UART

// TODO: input

use crate::spinlock::Spinlock;
use crate::uart::{Uart, UartReceiver};
use core::fmt::Write;
use core::mem::MaybeUninit;

pub fn init(uart: &'static mut Uart) {
    let console = Console::new(uart);
    let console_lock = Spinlock::new(console);
    unsafe { CONSOLE_SINGLETON.write(console_lock) };
}
static mut CONSOLE_SINGLETON: MaybeUninit<Spinlock<Console>> = MaybeUninit::uninit();
pub fn get() -> &'static Spinlock<Console> {
    unsafe { CONSOLE_SINGLETON.assume_init_mut() }
}

pub struct Console {
    uart: &'static mut Uart,
}
impl Console {
    fn new(uart: &'static mut Uart) -> Console {
        Console { uart }
    }

    /// Suitable for kernel use as it does not use interrupts
    fn puts_sync(&self, s: &str) {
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
        self.puts_sync(s);
        Ok(())
    }
}
