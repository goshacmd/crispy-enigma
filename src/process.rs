use core::arch::asm;
use core::mem::MaybeUninit;

use crate::kernel::get_hartid;
use crate::memory::{phys, vm, PhysicalAddress, VirtualAddress, PAGE_SIZE};
use crate::platform::QemuVirtMachine::{KERNEL_STACK_VIRT_ADDR, TRAPFRAME_VIRT_ADDR};
use crate::trap;

// WIP

// TODO: exit syscall + exit handling
// TODO: kill processes on exceptions (& log?)
// TODO: console syscall?
// TODO: clean up memory if any stage of process creation fails

// TODO: queue
static mut ONLY_PROCESS: MaybeUninit<Process> = MaybeUninit::uninit();

pub fn init() {
    unsafe {
        ONLY_PROCESS.write(create_process(PhysicalAddress::new(test_program as usize)));
    }
}

pub fn scheduler() -> ! {
    // TODO: support other harts
    // TODO: locks around each process

    if get_hartid() == 0 {
        // TODO proper scheduler
        let mut proc = unsafe { ONLY_PROCESS.assume_init_mut() };

        loop {
            trap::run_process_for_slice(&mut proc);
            println!("ran slice; back on main thread! a1={}", unsafe {
                (*proc.trapframe).a1
            });
        }
    }

    loop {}
}

const CODE_START_VIRT_ADDR: VirtualAddress = VirtualAddress::new(0x2000_0000);
const STACK_START_VIRT_ADDR: VirtualAddress = VirtualAddress::new(0x3000_0000);

pub struct Process {
    pub pid: u64,
    pub page_table: vm::RootPageTable,
    pub trapframe: *mut trap::Trapframe,
    pub kernel_thread_context: trap::HartContext,
    pub kernel_thread_stack_virt_start: usize,

    kernel_thread_stack_page: phys::PhysicalPage,
}

fn create_process(program_addr: PhysicalAddress) -> Process {
    // TODO: support arbitrary program length
    // TODO: support customizable stack length

    let page_table_frame =
        phys::zalloc().expect("could not allocate a physical page for process's page table");
    let mut page_table = vm::RootPageTable::from_physical_page(page_table_frame);

    // map kernel into process's address space
    vm::map_kernel_in_process_address_space(&mut page_table);

    // copy program code, allocate stack, etc
    let code_pages: usize = 1; //  TODO: not actually used yet
    let code_phys_page =
        phys::zalloc().expect("could not allocate a physical page for process's code");
    unsafe {
        core::ptr::copy(
            program_addr.as_byte_ptr_mut(),
            code_phys_page.as_byte_ptr_mut(),
            PAGE_SIZE,
        );
    }
    page_table
        .map_page(
            CODE_START_VIRT_ADDR.vpn(),
            code_phys_page.ppn(),
            vm::Permissions::ReadExecute,
            vm::AccessControl::UserAccessible,
        )
        .expect("could not map process's code page");
    let pc = CODE_START_VIRT_ADDR._as_usize();

    let stack_pages: usize = 1; // TODO: not actually used yet
    let stack_phys_page =
        phys::zalloc().expect("could not allocate a physical page for process's stack");
    page_table
        .map_page(
            STACK_START_VIRT_ADDR.vpn(),
            stack_phys_page.ppn(),
            vm::Permissions::ReadWrite,
            vm::AccessControl::UserAccessible,
        )
        .expect("could not map process's stack page");
    let sp = STACK_START_VIRT_ADDR.offset_by(PAGE_SIZE - 1)._as_usize();
    // TODO: stack guard page

    // trapframe
    let trapframe_phys_page =
        phys::zalloc().expect("could not allocate a physical page for process's trap frame");
    let trapframe = trapframe_phys_page
        .as_byte_ptr_mut()
        .cast::<trap::Trapframe>();
    unsafe {
        (*trapframe).sp = sp;
        (*trapframe).pc = pc;
    }
    page_table
        .map_page(
            TRAPFRAME_VIRT_ADDR.vpn(),
            trapframe_phys_page.ppn(),
            vm::Permissions::ReadWrite,
            vm::AccessControl::SupervisorOnly,
        )
        .expect("could not map process's trapframe page");

    // kernel thread's stack, etc
    let kernel_stack_page =
        phys::zalloc().expect("could not allocate a physical page for process's kernel stack");
    let kernel_stack_virt_addr = KERNEL_STACK_VIRT_ADDR;
    let kernel_stack_start_virt = KERNEL_STACK_VIRT_ADDR.offset_by(PAGE_SIZE - 1)._as_usize();
    page_table
        .map_page(
            kernel_stack_virt_addr.vpn(),
            kernel_stack_page.ppn(),
            vm::Permissions::ReadWrite,
            vm::AccessControl::SupervisorOnly,
        )
        .expect("could not map process's kernel thread stack page");
    // TODO: guard page after (technically before) kernel stack

    let mut kernel_thread_context = trap::HartContext::empty();
    kernel_thread_context.ra = trap::switch_to_user_mode as usize;
    kernel_thread_context.sp = kernel_stack_start_virt;

    Process {
        pid: 1,
        page_table,
        trapframe,
        kernel_thread_context,
        kernel_thread_stack_virt_start: kernel_stack_start_virt,
        kernel_thread_stack_page: kernel_stack_page,
    }
}

extern "C" fn test_program() {
    unsafe {
        asm!("li a1, 5");
        loop {
            asm!("addi a1, a1, 1");
        }
    }
}
