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
			let _ = write!(crate::console::get().lock(), $($args)+);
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
mod console;
mod context_switch;
mod exec;
mod kernel;
mod kernel_allocator;
mod machine_entry;
mod memory;
mod platform;
mod plic;
mod process;
mod program_loader;
mod riscv;
mod scheduler;
mod spinlock;
mod syscall;
mod trap;
mod uart;

// TODO: also call panic handler on machine interrupts due to illegal instructions in supervisor/kernel
#[panic_handler]
fn panic_handler(panic_info: &core::panic::PanicInfo) -> ! {
    // TODO: make sure this does not wait for console lock to avoid deadlock
    println!("kernel panic: {}", panic_info);
    // TODO: handle absence of console somehow
    loop {}
}
