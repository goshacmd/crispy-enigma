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
mod memory;
mod panic;
mod platform;
mod program_loader;
mod riscv;
mod share;
mod sleeplock;
mod spinlock;
mod time;
mod trap;
