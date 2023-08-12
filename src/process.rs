use alloc::boxed::Box;
use alloc::collections::VecDeque;
use core::mem::MaybeUninit;
use core::ops::DerefMut;
use core::sync::atomic::{AtomicU64, Ordering};

use crate::context_switch::{ThreadContext, Trapframe};
use crate::kernel::get_hartid;
use crate::memory::{vm, PhysicalAddress, PPN};
use crate::riscv::s_csr::Exception as CPUException;
use crate::spinlock::Spinlock;
use crate::trap::{self, switch_to_main_kernel_thread, ThreadInterruptsStatus};

// WIP

// TODO: kill processes on exceptions (& log?)
// TODO: clean up memory if any stage of process creation fails

static mut SCHEDULER: MaybeUninit<RoundRobinScheduler> = MaybeUninit::uninit();
fn get_scheduler() -> &'static mut RoundRobinScheduler {
    unsafe { SCHEDULER.assume_init_mut() }
}

pub fn init() {
    let scheduler = RoundRobinScheduler::new();
    unsafe { SCHEDULER.write(scheduler) };
    let scheduler = get_scheduler();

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
    let scheduler = get_scheduler();

    scheduler.scheduler();
}

pub fn yield_to_scheduler(current_process: &mut Process) {
    switch_to_main_kernel_thread(ProcessPollResult::Pending);
}

pub fn exit(exit_code: usize) -> ! {
    // TODO: clean up process memory
    // return to scheduler — not using yield_to_scheduler because we do not want the process to change status to runnable
    switch_to_main_kernel_thread(ProcessPollResult::Completed(exit_code));
    // will never return
    println!("zombie");
    loop {}
}

pub fn fault(exception: CPUException) -> ! {
    // TODO: clean up process memory
    // return to scheduler — not using yield_to_scheduler because we do not want the process to change status to runnable
    switch_to_main_kernel_thread(ProcessPollResult::Failed(exception));
    println!("zombie");
    loop {}
}

#[derive(Copy, Clone, Debug)]
enum ProcessCreationError {
    OutOfSlots,
}

// TODO: process affinity to hart to boost performance?
// TODO: priorities?
// TODO: limit max number of processes
const INITIAL_QUEUE_CAPACITY: usize = 16;
struct RoundRobinScheduler {
    // TODO: separate task list/table from task queue (which only needs task id)
    // boxed because vecdeque moves its elements, and we want process to have a stable address (for trapframe and kernel thread context)
    // TODO: do we even need locks around the process itself, given only one hart/scheduler can hold it at a time (by popping it off the queue)
    queue: Spinlock<VecDeque<Box<Spinlock<Process>>>>,
}
impl RoundRobinScheduler {
    pub fn new() -> RoundRobinScheduler {
        RoundRobinScheduler {
            queue: Spinlock::new(VecDeque::with_capacity(INITIAL_QUEUE_CAPACITY)),
        }
    }

    fn add_process(&mut self, process: Process) -> Result<(), ProcessCreationError> {
        let mut queue = self.queue.lock();
        queue.push_back(Box::new(Spinlock::new(process)));
        Ok(())
    }

    fn pop(&mut self) -> Option<Box<Spinlock<Process>>> {
        self.queue.lock().pop_front()
    }

    fn put_back(&mut self, boxed_process: Box<Spinlock<Process>>) {
        self.queue.lock().push_back(boxed_process)
    }

    fn scheduler(&mut self) -> ! {
        let hartid = get_hartid();
        loop {
            trap::interrupts_on();

            // FIXME: RUST WEIRD: if i log `trap::interrupts_enabled()` here, it will be false
            // but if I use innline assembly to read `sstatus` directly, then it will be correct
            // println!("ie {:?}", trap::interrupts_enabled());

            if let Some(boxed_process) = self.pop() {
                {
                    // this should unlock immediately since process is popped off the queue, so no other scheduler should have it
                    let mut process_guard = boxed_process.lock();
                    let process = process_guard.deref_mut(); // `*process_guard` tries to copy the process itself for some reason, not a give reference

                    if process.status != ProcessStatus::Runnable {
                        // FIXME: this causes the process to not be put back and therefore dropped
                        continue;
                    }

                    // println!("[hart {}] running pid={}", hartid, process.pid);

                    process.status = ProcessStatus::Running;
                    // process is borrowed mutably, but this is okay because
                    // `run_process_for_slice` will store it temporarily, and unset it before returning here
                    let poll_value = trap::run_process_for_slice(process);

                    match poll_value {
                        ProcessPollResult::Pending => {
                            process.status = ProcessStatus::Runnable;
                        }
                        ProcessPollResult::Completed(exit_code) => {
                            process.status =
                                ProcessStatus::Dead(ProcessTerminationCause::Exit(exit_code));
                            println!(
                                "[hart {}] process pid={} exited with code {}",
                                hartid, process.pid, exit_code
                            );
                        }
                        ProcessPollResult::Failed(exc) => {
                            process.status =
                                ProcessStatus::Dead(ProcessTerminationCause::Fault(exc));
                            println!(
                                "[hart {}] process pid={} terminated for {:?}",
                                hartid, process.pid, exc
                            );
                        }
                    }
                }

                // put it back on the queue
                self.put_back(boxed_process);
            }
        }
    }
}

/// Represents the result of running a process for a single timeslice
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ProcessPollResult {
    Pending,              // should run again
    Completed(usize),     // exited - with code
    Failed(CPUException), // ran into a CPU fault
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
    kernel_thread_interrupts_status: ThreadInterruptsStatus,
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

    #[inline]
    pub fn kernel_thread_interrupts_status_mut(&mut self) -> &mut ThreadInterruptsStatus {
        &mut self.kernel_thread_interrupts_status
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        // TODO
        panic!("should not be happening yet");
        println!("dropped process pid={}", self.pid);
    }
}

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
        kernel_thread_interrupts_status: ThreadInterruptsStatus::empty(),
    }
}

// FIXME: get rid of this once user programs can be loaded from ELF on disk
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
