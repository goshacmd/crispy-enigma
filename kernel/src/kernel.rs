//! Entry point of supervisor-mode kernel

use core::sync::atomic::{AtomicBool, Ordering};
use fdt::Fdt;

use crate::console;
use crate::device::{plic, uart::Uart, virtio_blk::VirtIOBlk};
use crate::disk;
use crate::exec;
use crate::kernel_allocator;
use crate::memory;
use crate::platform::QemuVirtMachine;
use crate::share::Global;
use crate::trap;

// longer-run TODOs:
// - testing
//   unit-ish: allocators, etc
//   integration/e2e
// - audit/ensure that some struct's are never clone/copy (e.g. process, etc)
// - stack unwinding/stack traces
// - gdb? support
// - specialized/visual debugger of QEMU OS state, time travel, and stuff

// shorter term TODOs:
// - heap memory allocator for kernel's own needs
// - grow kernel's stack if needed?
// - guard pages to detect kernel's own stack overflow (needs trap handler changes as well)
// - fix clippy warns
// - per-hart worker threads (+ async task executor)
// - panic on any hart should panic the entire OS

// immediate TODOs:
// - alt: large/huge pages for easier kernel ID mapping and mapping of kernel in process's address space
// - vm/page dealloc code structured so that when user process page table is destroyed, kernel page tables are never actually removed from memory
//   ^ and especially not actual kernel pages

static UART_SINGLETON: Global<Uart> =
    Global::new("uart already initialized", "uart not initialized");

pub fn try_get_uart() -> Option<&'static Uart> {
    UART_SINGLETON.try_get()
}

// TODO: handle similarly to disk interrupts (queue, stream, async task, all that)
pub fn handle_uart0_interrupt() {
    if let Some(uart) = try_get_uart() {
        uart.handle_interrupt();
    }
    console::reactor();
}
// FIXME: interrupt handlers should be lock free to avoid deadlock
pub fn handle_virtio0_interrupt() {
    disk::handle_virtio0_interrupt()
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

// TODO: move into `platform` module or a new/separate `device_tree` module or smth
static FDT: Global<(memory::PhysicalAddress, Fdt<'static>)> =
    Global::new("fdt already initialized", "fdt not yet initialized");
fn set_fdt(fdt_addr: memory::PhysicalAddress, fdt: Fdt<'static>) {
    FDT.init((fdt_addr, fdt));
}
pub fn get_fdt() -> &'static Fdt<'static> {
    &FDT.get().1
}
pub fn get_fdt_addr_and_sizd() -> (memory::PhysicalAddress, usize) {
    let addr = FDT.get().0;
    let size = get_fdt().total_size();
    (addr, size)
}

fn boot_hart_init(hartid: u8, fdt_ptr: *const u8) {
    unsafe {
        let uart = Uart::init(QemuVirtMachine::UART0);
        UART_SINGLETON.init(uart);
    }

    console::init(try_get_uart().unwrap());

    println!("kernel is booting, hart {}", hartid);
    println!("  UART initialized");

    // TODO: refactor fdt interfacing; also save the fdt for later use
    let fdt_phys_addr = memory::PhysicalAddress::new(fdt_ptr as usize);
    set_fdt(
        fdt_phys_addr,
        unsafe { fdt::Fdt::from_ptr(fdt_ptr) }.unwrap(),
    );
    let fdt = get_fdt();
    let cpu_count = fdt.cpus().count();
    let mem_size = crate::platform::QemuVirtMachine::ram_size();
    println!(
        "  fdt: found {} cpus, total RAM {} mb",
        cpu_count,
        mem_size / 1024 / 1024
    );
    println!("  FDT initialized");

    memory::phys::init();
    let kmem_stats = memory::phys::stats();
    println!(
        "  kernel page table initialized, total pages: {}, physical memory {:#x} - {:#x}",
        kmem_stats.num_pages, kmem_stats.phys_start, kmem_stats.phys_end,
    );

    kernel_allocator::init();
    console::finish_init();
    println!("  kernel heap initialized");

    // TODO: use FDT to initialize devices instead of harcoding addresses, etc

    memory::vm::init();
    memory::vm::init_hart();
    // memory::vm::print_kernel_debug_info();
    println!("  virtual memory initialized, switched to virtual addresses");

    exec::init_hart();

    trap::init();
    trap::init_hart();
    println!("  traps initialized");

    plic::init_hart();
    println!("  PLIC initialized");

    unsafe {
        let virtio_blk = VirtIOBlk::init(QemuVirtMachine::VIRTIO0).unwrap();
        println!(
            "  block device initialized (capacity = {} kb)",
            virtio_blk.capacity_kb()
        );
        disk::init_disk(virtio_blk);
    }

    exec::init_scheduler();
    println!("  process scheduler initialized");

    main_hart_signal_init_done();

    println!("kernel init completed, hart {}", hartid);
}

fn non_boot_hart_init(hartid: u8) {
    println!("hart {} starting", hartid);

    memory::vm::init_hart();
    exec::init_hart();
    trap::init_hart();
    plic::init_hart();

    println!("hart {} ready", hartid);
}

fn post_boot_hart(_hartid: u8) -> ! {
    let scheduler_ctx = unsafe { exec::get_hart_unchecked()._construct_scheduler_ctx_() };
    exec::scheduler(scheduler_ctx);
}

#[unsafe(no_mangle)]
pub extern "C" fn kmain(hartid: u64, fdt_ptr: *const u8) -> ! {
    // TODO: read fdt, use that for initializing devices

    let hartid = hartid as u8;

    if hartid == 0 {
        boot_hart_init(hartid, fdt_ptr);
        main_hart_signal_init_done();
    } else {
        wait_for_main_hart_init_signal();
        non_boot_hart_init(hartid);
    }

    post_boot_hart(hartid);
}
