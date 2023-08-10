use core::ops::DerefMut;
use core::sync::atomic::{AtomicU64, Ordering};

use crate::context_switch::{ThreadContext, Trapframe};
use crate::kernel::get_hartid;
use crate::memory::{vm, PhysicalAddress, PPN};
use crate::riscv::s_csr::Exception as CPUException;
use crate::spinlock::Spinlock;
use crate::trap::{self, switch_to_main_kernel_thread};

// WIP

// TODO: kill processes on exceptions (& log?)
// TODO: clean up memory if any stage of process creation fails

static mut SCHEDULER: RoundRobinScheduler = RoundRobinScheduler::new();

pub fn init() {
    let scheduler: &mut RoundRobinScheduler;
    unsafe { scheduler = &mut SCHEDULER };

    let (test_program_addr1, test_program_size1) = loader::load_test_program1();
    scheduler
        .add_process(create_process(test_program_addr1, test_program_size1))
        .expect("could not schedule test program 1");

    let (test_program_addr2, test_program_size2) = loader::load_test_program2();
    scheduler
        .add_process(create_process(test_program_addr2, test_program_size2))
        .expect("could not schedule test program 2");
}

pub fn scheduler() -> ! {
    // TODO: support other harts
    // TODO: locks around each process

    if get_hartid() == 0 {
        let scheduler: &mut RoundRobinScheduler;
        unsafe { scheduler = &mut SCHEDULER };

        scheduler.scheduler();
    }

    loop {}
}

pub fn yield_to_scheduler(current_process: &mut Process) {
    current_process.status = ProcessStatus::Runnable;
    switch_to_main_kernel_thread();
}

pub fn exit(current_process: &mut Process, exit_code: usize) -> ! {
    // TODO: clean up process memory
    current_process.status = ProcessStatus::Dead(ProcessTerminationCause::Exit(exit_code));
    // return to scheduler — not using yield_to_scheduler because we do not want the process to change status to runnable
    switch_to_main_kernel_thread();
    // will never return
    println!("zombie");
    loop {}
}

pub fn fault(current_process: &mut Process, exception: CPUException) -> ! {
    // TODO: clean up process memory
    current_process.status = ProcessStatus::Dead(ProcessTerminationCause::Fault(exception));
    // return to scheduler — not using yield_to_scheduler because we do not want the process to change status to runnable
    switch_to_main_kernel_thread();
    println!("zombie");
    loop {}
}

#[derive(Copy, Clone, Debug)]
enum ProcessCreationError {
    OutOfSlots,
}

// TODO: support multiple processes
// TODO: support multiple harts
// TODO: locks around each process so that process picking & updating is synchronized
// TODO: queue (might be better to implement with kernel heap so that max process limit can be avoided)
// TODO: priorities?
const MAX_PROCESSES: usize = 4;
struct RoundRobinScheduler {
    processes: [Option<Spinlock<Process>>; MAX_PROCESSES],
}
impl RoundRobinScheduler {
    pub const fn new() -> RoundRobinScheduler {
        RoundRobinScheduler {
            processes: [None, None, None, None],
        }
    }

    fn add_process(&mut self, process: Process) -> Result<(), ProcessCreationError> {
        // TODO: lock?
        for i in 0..MAX_PROCESSES {
            if self.processes[i].is_none() {
                self.processes[i] = Some(Spinlock::new(process));
                return Ok(());
            }
        }
        Err(ProcessCreationError::OutOfSlots)
    }

    fn scheduler(&mut self) -> ! {
        let hartid = get_hartid();
        loop {
            trap::interrupts_on();

            for maybe_process in &mut self.processes {
                match maybe_process {
                    None => continue,
                    Some(ref mut locked_process) => {
                        // will auto-lock upon exit of this scope, aka when continuing the loop
                        let mut process_guard = locked_process.lock();
                        let process = process_guard.deref_mut(); // `*process_guard` tries to copy the process itself for some reason, not a give reference

                        if process.status != ProcessStatus::Runnable {
                            continue;
                        }

                        // println!("[hart {}] running pid={}", hartid, process.pid);

                        process.status = ProcessStatus::Running;
                        // process is borrowed mutably, but this is okay because
                        // `run_process_for_slice` will store it temporarily, and unset it before returning here
                        trap::run_process_for_slice(process);

                        if let ProcessStatus::Dead(cause) = process.status {
                            match cause {
                                ProcessTerminationCause::Exit(code) => println!(
                                    "[hart {}] process pid={} exited with code {}",
                                    hartid, process.pid, code
                                ),
                                ProcessTerminationCause::Fault(exc) => {
                                    println!(
                                        "[hart {}] process pid={} terminated for {:?}",
                                        hartid, process.pid, exc
                                    )
                                }
                            }
                        }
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
    Dead(ProcessTerminationCause),
}

#[derive(Copy, Clone, Debug, PartialEq, PartialOrd)]
pub enum ProcessTerminationCause {
    Exit(usize), // exit code
    Fault(CPUException),
}

static mut NEXT_PID: AtomicU64 = AtomicU64::new(1);
fn get_next_pid() -> u64 {
    unsafe { &NEXT_PID }.fetch_add(1, Ordering::SeqCst)
}

pub struct Process {
    pub pid: u64,
    pub status: ProcessStatus,
    memory: vm::ProcessVirtualMemory,
    kernel_thread_context: ThreadContext,
}
impl Process {
    #[inline]
    pub fn trapframe(&self) -> &Trapframe {
        self.memory.trapframe()
    }

    #[inline]
    pub fn trapframe_mut(&mut self) -> &mut Trapframe {
        self.memory.trapframe_mut()
    }

    #[inline]
    pub fn page_table_ppn(&self) -> PPN {
        self.memory.page_table_ppn()
    }

    #[inline]
    pub fn memory(&self) -> &vm::ProcessVirtualMemory {
        &self.memory
    }

    #[inline]
    pub fn kernel_thread_context_mut(&mut self) -> &mut ThreadContext {
        &mut self.kernel_thread_context
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        // TODO
        println!("dropped process pid={}", self.pid);
    }
}

// TODO: smth like this to store on HartExec?
// struct CurrentProcessReference {
//     process: *mut Process,
//     invalidated: AtomicBool,
// }
// impl CurrentProcessReference {
//     fn new(process: &mut Process) -> Self {
//         CurrentProcessReference {
//             process: process,
//             invalidated: AtomicBool::new(false),
//         }
//     }
// }

// impl Deref for CurrentProcessReference {}

fn create_process(program_addr: PhysicalAddress, program_size: usize) -> Process {
    let mut memory =
        vm::ProcessVirtualMemory::init().expect("could not allocate memory for the process");
    memory.load_program_code(program_addr, program_size); // FIXME

    let mut kernel_thread_context = ThreadContext::empty();
    kernel_thread_context.ra = trap::switch_to_user_mode as usize;
    kernel_thread_context.sp = memory.kernel_stack_start_virt_addr()._as_usize();

    Process {
        pid: get_next_pid(),
        status: ProcessStatus::Runnable,
        memory,
        kernel_thread_context,
    }
}

mod loader {
    use crate::memory::{PhysicalAddress, PAGE_SIZE};

    macro_rules! syscall_print {
        ($x:expr) => {
            asm!("li a7, 1", "ecall", in("a0") $x);
        };
    }

    macro_rules! syscall_exit {
        ($x:expr) => {
            asm!("li a7, 9", "ecall", in("a0") $x);
        };
    }

    const TEST_PROGRAM_SIZE: usize = PAGE_SIZE;

    mod test_program1 {
        use core::arch::asm;

        pub extern "C" fn test_program1() {
            unsafe {
                asm!("li a1, 5");
                let mut x = 5;
                loop {
                    asm!("addi a1, a1, 1");
                    x += 1;

                    if x % 500000000 == 0 {
                        (800 as *mut u8).write(1);
                        break;
                    }

                    if x % 100000000 == 0 {
                        syscall_print!(x);
                    }
                }
                syscall_exit!(0);
            }
        }
    }

    pub fn load_test_program1() -> (PhysicalAddress, usize) {
        let program_addr = PhysicalAddress::new(test_program1::test_program1 as usize);
        let program_size = TEST_PROGRAM_SIZE;

        (program_addr, program_size)
    }

    mod test_program2 {
        use core::arch::asm;

        pub extern "C" fn test_program2() {
            unsafe {
                asm!("li a1, 5");
                let mut x = 0;
                loop {
                    asm!("addi a1, a1, 1");
                    x += 1;

                    if x % 50 == 0 {
                        break;
                    }

                    if x % 10 == 0 {
                        syscall_print!(x);
                    }
                }
                syscall_exit!(0);
            }
        }
    }

    pub fn load_test_program2() -> (PhysicalAddress, usize) {
        let program_addr = PhysicalAddress::new(test_program2::test_program2 as usize);
        let program_size = TEST_PROGRAM_SIZE;

        (program_addr, program_size)
    }
}
