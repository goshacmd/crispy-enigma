//! Package root + machine-mode entry point

#![no_main]
#![no_std]

#[macro_export]
macro_rules! print
{
	($($args:tt)+) => ({
			use core::fmt::Write;
			let _ = write!(crate::console::get(), $($args)+);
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

mod console;
mod kernel;
mod kmem;
mod machine_entry;
mod platform;
mod riscv;
mod spinlock;
mod trap;
mod uart;
mod util;
mod vm;

// TODO: also call panic handler on machine interrupts due to illegal instructions in supervisor/kernel
#[panic_handler]
fn panic_handler(panic_info: &core::panic::PanicInfo) -> ! {
    println!("kernel panic: {}", panic_info);
    // TODO: handle absence of console somehow
    loop {}
}
