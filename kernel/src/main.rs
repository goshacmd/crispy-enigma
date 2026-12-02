//! Package root + machine-mode entry point

#![no_main]
#![no_std]

extern crate alloc;

#[macro_use]
mod print;

mod allocator;
mod arch;
mod bitset;
mod console;
mod device;
mod disk;
mod exec;
mod irq;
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
