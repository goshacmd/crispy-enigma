//! Console IO via UART

// TODO: input

use core::fmt::Write;

use crate::device::uart::Uart;
use crate::share::Global;
use crate::spinlock::Spinlock;

pub fn init(uart: &'static Uart) {
    let console = Console::new(uart);
    let console_lock = Spinlock::new(console, "console");
    CONSOLE_SINGLETON.init(console_lock);
}
static CONSOLE_SINGLETON: Global<Spinlock<Console>> =
    Global::new("console already initialized", "console not initialized");
pub fn get() -> &'static Spinlock<Console> {
    CONSOLE_SINGLETON.get()
}

pub struct Console {
    uart: &'static Uart,
}
impl Console {
    fn new(uart: &'static Uart) -> Console {
        Console { uart }
    }

    /// Suitable for kernel use as it does not use interrupts
    fn puts_sync(&self, s: &str) {
        self.uart.puts_sync(s);
    }

    pub fn receive_uart_char(&mut self, ch: char) {
        // this is called while a lock on console is held, therefore we can't use println! here directly
        // FIXME: do something other than echo
        match ch {
            BACKSPACE_IN | BACKSPACE_OUT => {
                self.uart.putc_sync(BACKSPACE_OUT);
                self.uart.putc_sync(' ');
                self.uart.putc_sync(BACKSPACE_OUT);
            }
            // newline
            NEWLINE_1 | NEWLINE_2 => self.uart.putc_sync('\n'),
            _ => self.uart.putc_sync(ch),
        }
    }
}
const BACKSPACE_IN: char = 127 as char;
const BACKSPACE_OUT: char = 8 as char;
const NEWLINE_1: char = 10 as char;
const NEWLINE_2: char = 13 as char;

impl Write for Console {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        self.puts_sync(s);
        Ok(())
    }
}
