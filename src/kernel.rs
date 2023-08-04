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
        // TODO: not ideal to have here, but putting this into `console::init` was giving borrow check errors
        get_uart().add_input_receiver(console::get());

        println!("kernel is booting, hart {}", hartid);
        println!("  UART initialized");

        memory::phys::init();
        let kmem_stats = memory::phys::stats();
        println!(
            "  kernel page table initialized, total pages: {}, physical memory {:#x} - {:#x}",
            kmem_stats.num_pages, kmem_stats.phys_start, kmem_stats.phys_end,
        );

        memory::vm::init();
        // FIXME: this should not break! something is wrong
        // memory::vm::print_debug_info(memory::vm::get_kernel_page_table());
        memory::vm::init_hart();
        println!("  virtual memory initialized");

        trap::init();
        trap::init_hart();
        println!("  traps initialized");

        plic::init_hart();
        println!("  PLIC initialized");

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
