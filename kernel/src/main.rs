//! Package root + machine-mode entry point

#![no_main]
#![no_std]

extern crate alloc;

#[macro_export]
macro_rules! print
{
	($($args:tt)+) => ({
			use core::fmt::Write;
      // Using .lock here will make sure that no two consumers try to write to the console concurrently
			let _ = write!($crate::console::get().lock(), $($args)+);
	});
}
#[macro_export]
macro_rules! println
{
	() => ({
		print!("\n")
	});
	($fmt:expr) => ({
		print!(concat!($fmt, "\n"))
	});
	($fmt:expr, $($args:tt)+) => ({
		print!(concat!($fmt, "\n"), $($args)+)
	});
}

mod allocator;
mod arch;
mod bitset;
mod console;
mod device;
mod disk;
mod exec;
mod kernel;
mod kernel_allocator;
mod machine_entry;
mod memory;
mod platform;
mod program_loader;
mod riscv;
mod share;
mod sleeplock;
mod spinlock;
mod time;
mod trap;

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

// TODO: also call panic handler on machine interrupts due to illegal instructions in supervisor/kernel
#[panic_handler]
fn panic_handler(panic_info: &core::panic::PanicInfo) -> ! {
    // TODO: make sure this does not wait for console lock to avoid deadlock
    dangerous_println!("kernel panic: {}", panic_info);
    // TODO: halt other harts, too
    // TODO: handle absence of console somehow
    loop {}
}
