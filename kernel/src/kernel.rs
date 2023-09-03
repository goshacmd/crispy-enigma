//! Entry point of supervisor-mode kernel

use core::arch::asm;
use core::sync::atomic::{AtomicBool, Ordering};

use crate::console;
use crate::device::{plic, uart::Uart, virtio_blk::VirtIOBlk};
use crate::exec;
use crate::kernel_allocator;
use crate::memory;
use crate::platform::QemuVirtMachine;
use crate::share::Global;
use crate::spinlock::Spinlock;
use crate::trap;

// longer-run TODOs:
// - testing
//   unit-ish: allocators, etc
//   integration/e2e
// - audit/ensure that some struct's are never clone/copy (e.g. process, etc)

// shorter term TODOs:
// - heap memory allocator for kernel's own needs
// - grow kernel's stack if needed?
// - guard pages to detect kernel's own stack overflow
// - fix clippy warns
// - per-hart worker threads (+ async task executor)
// - panic on any hart should panic the entire OS

// immediate TODOs:
// - alt: large/huge pages for easier kernel ID mapping and mapping of kernel in process's address space
// - vm/page dealloc code structured so that when user process page table is destroyed, kernel page tables are never actually removed from memory
//   ^ and especially not actual kernel pages

/// Current hart ID. machine mode starter puts hartid into tp register, which this helper reads
#[inline]
pub fn get_hartid() -> u8 {
    let hartid: u8;
    unsafe { asm!("mv {0}, tp", out(reg) hartid) }
    hartid
}

static UART_SINGLETON: Global<Uart> =
    Global::new("uart already initialized", "uart not initialized");

pub fn get_uart() -> &'static Uart {
    UART_SINGLETON.get()
}

static VIRTIO_BLK_SINGLETON: Global<Spinlock<VirtIOBlk>> = Global::new(
    "virtio blk already initialized",
    "virtio blk not initialized",
);
pub fn get_virtio_blk() -> &'static Spinlock<VirtIOBlk> {
    VIRTIO_BLK_SINGLETON.get()
}

pub fn handle_uart0_interrupt() {
    get_uart().handle_interrupt()
}
// FIXME: interrupt handlers should be lock free to avoid deadlock
pub fn handle_virtio0_interrupt() {
    get_virtio_blk().lock().handle_interrupt()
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
        let uart = Uart::init(QemuVirtMachine::UART0);
        UART_SINGLETON.init(uart);

        console::init(get_uart());

        println!("kernel is booting, hart {}", hartid);
        println!("  UART initialized");

        memory::phys::init();
        let kmem_stats = memory::phys::stats();
        println!(
            "  kernel page table initialized, total pages: {}, physical memory {:#x} - {:#x}",
            kmem_stats.num_pages, kmem_stats.phys_start, kmem_stats.phys_end,
        );

        kernel_allocator::init();
        println!("  kernel heap initialized");

        memory::vm::init();
        memory::vm::init_hart();
        // memory::vm::print_kernel_debug_info();
        println!("  virtual memory initialized, switched to virtual addresses");

        trap::init();
        trap::init_hart();
        println!("  traps initialized");

        plic::init_hart();
        println!("  PLIC initialized");

        let virtio_blk = VirtIOBlk::init(QemuVirtMachine::VIRTIO0).unwrap();
        VIRTIO_BLK_SINGLETON.init(Spinlock::new(virtio_blk));
        println!(
            "  block device initialized (capacity = {} kb)",
            get_virtio_blk().lock().capacity_kb()
        );

        exec::init();
        println!("  process scheduler initialized");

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

    exec::scheduler();
}
