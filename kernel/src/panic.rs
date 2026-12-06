use core::sync::atomic::{AtomicBool, Ordering};

use crate::device::uart::Uart;
use crate::kernel::try_get_uart;
use crate::trap::bare_interrupts_off;

struct PanicWriter(&'static Uart);

impl core::fmt::Write for PanicWriter {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        self.0.puts_sync(s);
        Ok(())
    }
}

static HAS_PANICKED: AtomicBool = AtomicBool::new(false);

// FIXME: smarter checking instead of checking on every clock tick
// TODO: should also somehow work in cases where interrupts are turned off (waiting for a spinlock)
// TODO: also prevent console logs if a panic has already occurred?
pub fn has_panicked() -> bool {
    HAS_PANICKED.load(Ordering::Relaxed)
}

// TODO: also call panic handler on machine interrupts due to illegal instructions in supervisor/kernel
#[panic_handler]
fn panic_handler(panic_info: &core::panic::PanicInfo) -> ! {
    bare_interrupts_off();
    HAS_PANICKED.store(true, Ordering::SeqCst);
    if let Some(uart) = try_get_uart() {
        use core::fmt::Write;
        let _ = writeln!(PanicWriter(uart), "kernel panic: {}", panic_info);
    }

    loop {}
}
