//! Console IO via UART

// TODO: input

use core::fmt::Write;
use core::future::Future;
use core::pin::Pin;
use core::task::{Context, Poll};
use crossbeam::queue::ArrayQueue;
use futures_util::task::AtomicWaker;

use crate::device::uart::Uart;
use crate::share::Global;
use crate::spinlock::Spinlock;

pub fn init(uart: &'static Uart) {
    let console = Console::new(uart);
    let console_lock = Spinlock::new(console, "console");
    CONSOLE_SINGLETON.init(console_lock);
}
pub fn finish_init() {
    CHAR_QUEUE.init(ArrayQueue::new(64)); // FIXME: find ideal number
}
static CONSOLE_SINGLETON: Global<Spinlock<Console>> =
    Global::new("console already initialized", "console not initialized");
pub fn get() -> &'static Spinlock<Console> {
    CONSOLE_SINGLETON.get()
}

pub fn add_char_to_queue(ch: char) {
    CHAR_QUEUE.get().push(ch).unwrap();
}
static CHAR_QUEUE: Global<ArrayQueue<char>> = Global::new(
    "char queue already initialized",
    "char queue not initialized",
);
// FIXME: support multiple wakers (comes with challenges)
static CHAR_WAKER: AtomicWaker = AtomicWaker::new();

pub fn reactor() {
    if let Some(waker) = CHAR_WAKER.take() {
        waker.wake_by_ref();
    }
}

struct ReadChar {}
impl Future for ReadChar {
    type Output = char;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        if let Some(ch) = CHAR_QUEUE.get().pop() {
            Poll::Ready(ch)
        } else {
            CHAR_WAKER.register(cx.waker());
            Poll::Pending
        }
    }
}

fn read_char() -> ReadChar {
    ReadChar {}
}

pub async fn console_echo_task() {
    let uart = crate::kernel::try_get_uart().unwrap();
    loop {
        let ch = read_char().await;
        match ch {
            BACKSPACE_IN | BACKSPACE_OUT => {
                uart.putc_sync(BACKSPACE_OUT);
                uart.putc_sync(' ');
                uart.putc_sync(BACKSPACE_OUT);
            }
            // newline
            NEWLINE_1 | NEWLINE_2 => uart.putc_sync('\n'),
            _ => uart.putc_sync(ch),
        }
    }
}
const BACKSPACE_IN: char = 127 as char;
const BACKSPACE_OUT: char = 8 as char;
const NEWLINE_1: char = 10 as char;
const NEWLINE_2: char = 13 as char;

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
}

impl Write for Console {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        self.puts_sync(s);
        Ok(())
    }
}
