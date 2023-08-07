//! Entry point of supervisor-mode kernel

use core::arch::asm;
use core::mem::MaybeUninit;
use core::sync::atomic::{AtomicBool, Ordering};

use crate::console;
use crate::memory;
use crate::platform::QemuVirtMachine;
use crate::plic;
use crate::trap;
use crate::uart::Uart;

// longer-run TODOs:
// - testing

// shorter term TODOs:
// - heap memory allocator for kernel's own needs
// - grow kernel's stack if needed?
// - guard pages to detect kernel's own stack overflow

// immediate TODOs:
// - macros for parts of context-switch related code, maybe? see https://github.com/RWTH-OS/eduOS-rs/blob/master/src/arch/x86_64/kernel/switch.rs#L65
//   this could make context & even mode switch code easier to grasp and maintain
//
// - use PhysicalAddress type for platform/devices (& efficiently resolve this to physical addresses, based on
//   e.g. whether kernel vm table has been activated, without needing to walk the actual kernel table)
//
// - map devices into higher memory addresses, so that everything up to 0x8000_0000 can be used by user space in a way that allows each
//   virtual address space to have full kernel part of the space from 0x8000_0000 on, thereby eliminating the need for trampoline-style tricks
//
//   potentially, kernel itself might need to be not identity-mapped but mapped to higher addresses too, if we want to allow more than roughly 2Gb of user space memory
//   (probably not a relevant consideration right now)
//
//   see also https://github.com/seL4/seL4/blob/master/include/arch/riscv/arch/64/mode/hardware.h
//
// - each process's page table can have an entry that points to kernel page tables, which would eliminate the need to duplicate all kernel _entries_ in each process's tables
// - alt: large/huge pages
// - (based on the above) vm/page dealloc code structured so that when user process page table is destroyed, kernel page tables are never actually removed from memory
//   ^ and especially not actual kernel pages

/// Current hart ID. machine mode starter puts hartid into tp register, which this helper reads
#[inline]
pub fn get_hartid() -> u8 {
    let hartid: u8;
    unsafe { asm!("mv {0}, tp", out(reg) hartid) }
    return hartid;
}

static mut UART_SINGLETON: MaybeUninit<Uart> = MaybeUninit::uninit();
pub fn get_uart() -> &'static mut Uart {
    unsafe { UART_SINGLETON.assume_init_mut() }
}

// keeps track of whether hart 0 has finished initializing
static MAIN_HART_INITIALIZED: AtomicBool = AtomicBool::new(false);
#[inline]
fn main_hart_signal_init_done() {
    MAIN_HART_INITIALIZED.store(true, Ordering::SeqCst)
}
#[inline]
fn wait_for_main_hart_init_signal() {
    while !MAIN_HART_INITIALIZED.load(Ordering::SeqCst) {}
}

#[no_mangle]
pub extern "C" fn kmain() -> ! {
    let hartid = get_hartid();

    if hartid == 0 {
        let mut uart = Uart::new(QemuVirtMachine::UART0);
        uart.init();
        unsafe { UART_SINGLETON.write(uart) };

        console::init(get_uart());

        println!("kernel is booting, hart {}", hartid);
        println!("  UART initialized");

        memory::phys::init();
        let kmem_stats = memory::phys::stats();
        println!(
            "  kernel page table initialized, total pages: {}, physical memory {:#x} - {:#x}",
            kmem_stats.num_pages, kmem_stats.phys_start, kmem_stats.phys_end,
        );

        memory::vm::init();
        memory::vm::init_hart();
        println!("  virtual memory initialized");

        trap::init();
        trap::init_hart();
        println!("  traps initialized");

        plic::init_hart();
        println!("  PLIC initialized");

        // memory::vm::print_debug_info(memory::vm::get_kernel_page_table());

        main_hart_signal_init_done();

        println!("kernel init completed, hart {}", hartid);
    } else {
        wait_for_main_hart_init_signal();

        println!("hart {} starting", hartid);

        memory::vm::init_hart();
        trap::init_hart();
        plic::init_hart();

        println!("hart {} ready", hartid);
    }

    loop {}
}
