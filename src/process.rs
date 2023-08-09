use crate::kernel::get_hartid;
use crate::memory::{vm, PhysicalAddress, PPN};
use crate::trap::{self, switch_to_main_kernel_thread};

// WIP

// TODO: exit syscall + exit handling
// TODO: kill processes on exceptions (& log?)
// TODO: console syscall?
// TODO: clean up memory if any stage of process creation fails

// TODO: queue
static mut SINGLE_PROCESS_SCHEDULER: SingleProcessScheduler = SingleProcessScheduler::new();

pub fn init() {
    let (test_program_addr, test_program_size) = loader::load_test_program();
    let mut scheduler: &mut SingleProcessScheduler;
    unsafe { scheduler = &mut SINGLE_PROCESS_SCHEDULER };
    scheduler
        .add_process(create_process(test_program_addr, test_program_size))
        .expect("could not schedule test program");
}

pub fn yield_to_scheduler(current_process: &mut Process) {
    current_process.status = ProcessStatus::Runnable;
    switch_to_main_kernel_thread(current_process);
}

pub fn scheduler() -> ! {
    // TODO: support other harts
    // TODO: locks around each process

    if get_hartid() == 0 {
        // TODO proper scheduler
        let mut scheduler: &mut SingleProcessScheduler;
        unsafe { scheduler = &mut SINGLE_PROCESS_SCHEDULER };

        scheduler.scheduler();
    }

    loop {}
}

#[derive(Copy, Clone, Debug)]
enum ProcessCreationError {
    OutOfSlots,
}

// TODO: support multiple processes
// TODO: support multiple harts
// TODO: locks around each process so that process picking & updating is synchronized
struct SingleProcessScheduler {
    only_process: Option<Process>,
}
impl SingleProcessScheduler {
    pub const fn new() -> SingleProcessScheduler {
        SingleProcessScheduler { only_process: None }
    }

    fn add_process(&mut self, process: Process) -> Result<(), ProcessCreationError> {
        match &self.only_process {
            Some(_) => Err(ProcessCreationError::OutOfSlots),
            None => {
                self.only_process = Some(process);
                Ok(())
            }
        }
    }

    fn scheduler(&mut self) -> ! {
        loop {
            trap::interrupts_on();

            match &mut self.only_process {
                None => continue,
                Some(ref mut process) => {
                    // TODO: lock
                    if process.status != ProcessStatus::Runnable {
                        continue;
                    }

                    process.status = ProcessStatus::Running;
                    trap::run_process_for_slice(process);

                    if process.status == ProcessStatus::Dead {
                        println!("process exited");
                    }
                }
            }
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, PartialOrd)]
pub enum ProcessStatus {
    Runnable,
    Running,
    Dead,
}

pub struct Process {
    pub pid: u64,
    pub status: ProcessStatus,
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

fn create_process(program_addr: PhysicalAddress, program_size: usize) -> Process {
    let mut memory =
        vm::ProcessVirtualMemory::init().expect("could not allocate memory for the process");
    memory.load_program_code(program_addr, program_size); // FIXME

    let mut kernel_thread_context = trap::HartContext::empty();
    kernel_thread_context.ra = trap::switch_to_user_mode as usize;
    kernel_thread_context.sp = memory.kernel_stack_start_virt_addr()._as_usize();

    Process {
        pid: 1, // FIXME atomic counter
        status: ProcessStatus::Runnable,
        memory,
        kernel_thread_context,
    }
}

mod loader {
    use crate::memory::{PhysicalAddress, PAGE_SIZE};
    use core::arch::asm;

    macro_rules! syscall_print {
        ($x:expr) => {
            unsafe { asm!("li a7, 1", "ecall", in("a0") $x); }
        };
    }

    macro_rules! syscall_exit {
        ($x:expr) => {
            unsafe { asm!("li a7, 9", "ecall", in("a0") $x); }
        };
    }

    const TEST_PROGRAM_SIZE: usize = PAGE_SIZE;
    extern "C" fn test_program() {
        unsafe {
            asm!("li a1, 5");
            let mut x = 5;
            loop {
                asm!("addi a1, a1, 1");
                x += 1;

                if x % 500000000 == 0 {
                    break;
                }

                if x % 100000000 == 0 {
                    syscall_print!(x);
                }
            }
            syscall_exit!(0);
        }
    }

    pub fn load_test_program() -> (PhysicalAddress, usize) {
        let program_addr = PhysicalAddress::new(test_program as usize);
        let program_size = TEST_PROGRAM_SIZE;

        (program_addr, program_size)
    }
}
