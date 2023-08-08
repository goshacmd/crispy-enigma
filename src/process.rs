use core::arch::asm;
use core::mem::MaybeUninit;

use crate::kernel::get_hartid;
use crate::memory::{vm, PhysicalAddress, VirtualAddress, PAGE_SIZE, PPN};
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
            println!("ran slice; back on main thread! a1={}", proc.trapframe().a1);
        }
    }

    loop {}
}

const CODE_START_VIRT_ADDR: VirtualAddress = VirtualAddress::new(0x2000_0000);
const STACK_START_VIRT_ADDR: VirtualAddress = VirtualAddress::new(0x3000_0000);

pub struct Process {
    pub pid: u64,
    pub memory: vm::ProcessVirtualMemory,
    pub kernel_thread_context: trap::HartContext,
}
impl Process {
    #[inline]
    pub fn trapframe(&mut self) -> &trap::Trapframe {
        self.memory.trapframe()
    }

    #[inline]
    pub fn trapframe_mut(&mut self) -> &mut trap::Trapframe {
        self.memory.trapframe_mut()
    }

    #[inline]
    pub fn page_table_ppn(&self) -> PPN {
        self.memory.page_table_ppn()
    }
}

fn create_process(program_addr: PhysicalAddress) -> Process {
    // TODO: support arbitrary program length
    // TODO: support customizable stack length

    let mut memory =
        vm::ProcessVirtualMemory::init().expect("could not allocate memory for the process");
    memory.load_program_code(program_addr, PAGE_SIZE); // FIXME

    let mut kernel_thread_context = trap::HartContext::empty();
    kernel_thread_context.ra = trap::switch_to_user_mode as usize;
    kernel_thread_context.sp = memory.kernel_stack_start_virt_addr()._as_usize();

    Process {
        pid: 1, // FIXME atomic counter
        memory,
        kernel_thread_context,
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
