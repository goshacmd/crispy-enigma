//! Entry point of supervisor-mode kernel

use core::arch::asm;
use core::mem::MaybeUninit;
use core::sync::atomic::{AtomicBool, Ordering};

use crate::console;
use crate::kmem;
use crate::platform::QemuVirtMachine;
use crate::trap;
use crate::uart::Uart;
use crate::vm;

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
pub extern "C" fn kmain() {
    let hartid = get_hartid();

    if hartid == 0 {
        let mut uart = Uart::new(QemuVirtMachine::UART0);
        uart.init();
        unsafe { UART_SINGLETON.write(uart) };

        console::init(get_uart());

        println!("kernel is booting, hart {}", hartid);
        println!("  UART initialized");

        kmem::init();
        let kmem_stats = kmem::stats();
        println!(
            "  kernel page table initialized, total pages: {}, physical memory {:#x} - {:#x}",
            kmem_stats.num_pages, kmem_stats.phys_start, kmem_stats.phys_end,
        );

        vm::init();
        // FIXME: this should not break! something is wrong
        // vm::print_debug_info(vm::get_kernel_page_table());
        vm::init_hart();
        println!("  virtual memory initialized");

        trap::init();
        // FIXME: not working properly?
        // trap::init_hart();
        println!("  traps initialized");

        // TODO: including illegal instructions/etc that occurred in kernel

        main_hart_signal_init_done();

        println!("kernel init completed, hart {}", hartid);
    } else {
        wait_for_main_hart_init_signal();

        println!("hart {} starting", hartid);

        vm::init_hart();
        // FIXME
        // trap::init_hart();

        println!("hart {} ready", hartid);
    }

    loop {}
}
