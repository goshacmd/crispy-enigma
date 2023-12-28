use core::sync::atomic::{AtomicBool, Ordering};

/// print! that does not wait for console deadlock. meant to be used in exceptional situations only
#[macro_export]
macro_rules! dangerous_print
{
	($($args:tt)+) => ({
			use core::fmt::Write;
			let _ = write!($crate::console::get()._dangerous_get(), $($args)+);
	});
}
/// println! that does not wait for console deadlock. meant to be used in exceptional situations only
#[macro_export]
macro_rules! dangerous_println
{
	() => ({
		dangerous_print!("\n")
	});
	($fmt:expr) => ({
		dangerous_print!(concat!($fmt, "\n"))
	});
	($fmt:expr, $($args:tt)+) => ({
		dangerous_print!(concat!($fmt, "\n"), $($args)+)
	});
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
    // TODO: make sure this does not wait for console lock to avoid deadlock
    dangerous_println!("kernel panic: {}", panic_info);
    // TODO: halt other harts, too
    // TODO: handle absence of console somehow

    // FIXME: moving this before the print results in the message not getting printed
    //        but keeping it here lets other harts work (and print) after the panic for a bit
    HAS_PANICKED.store(true, Ordering::SeqCst);

    loop {}
}
