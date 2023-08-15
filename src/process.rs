use alloc::boxed::Box;
use alloc::collections::{BTreeMap, VecDeque};
use alloc::sync::Arc;
use core::mem::MaybeUninit;
use core::ops::DerefMut;
use core::sync::atomic::{AtomicU64, Ordering};

use crate::context_switch::Trapframe;
use crate::exec::{main_kernel_thread, process_kernel_thread, KernelThread};
use crate::kernel::get_hartid;
use crate::memory::{vm, PhysicalAddress, PPN};
use crate::riscv::s_csr::Exception as CPUException;
use crate::spinlock::Spinlock;
use crate::trap;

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

pub fn yield_to_scheduler() {
    process_kernel_thread::yield_to_main(ProcessPollResult::Pending);
}

pub fn exit(exit_code: usize) -> ! {
    // TODO: clean up process memory
    // return to scheduler — not using yield_to_scheduler because we do not want the process to change status to runnable
    process_kernel_thread::yield_to_main(ProcessPollResult::Completed(exit_code));
    // will never return
    println!("zombie");
    loop {}
}

pub fn fault(exception: CPUException) -> ! {
    // TODO: clean up process memory
    // return to scheduler — not using yield_to_scheduler because we do not want the process to change status to runnable
    process_kernel_thread::yield_to_main(ProcessPollResult::Failed(exception));
    // will never return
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
    // TODO: spinlock
    // TODO: RwLock might be an even better fit?
    // TODO: something lighter than Arc?
    process_map: Spinlock<BTreeMap<ProcessId, Arc<Spinlock<Process>>>>,
    // TODO: separate task list/table from task queue (which only needs task id)
    // boxed because vecdeque moves its elements, and we want process to have a stable address (for trapframe and kernel thread context)
    // TODO: do we even need locks around the process itself, given only one hart/scheduler can hold it at a time (by popping it off the queue)
    queue: Spinlock<VecDeque<ProcessId>>, // only runnable processes end up here
}
impl RoundRobinScheduler {
    pub fn new() -> RoundRobinScheduler {
        RoundRobinScheduler {
            process_map: Spinlock::new(BTreeMap::new()),
            queue: Spinlock::new(VecDeque::with_capacity(INITIAL_QUEUE_CAPACITY)),
        }
    }

    fn add_process(&mut self, process: Process) -> Result<(), ProcessCreationError> {
        let pid = process.pid;
        self.process_map
            .lock()
            .insert(pid, Arc::new(Spinlock::new(process)));
        self.queue.lock().push_back(pid);
        Ok(())
    }

    fn pop(&mut self) -> Option<(ProcessId, Arc<Spinlock<Process>>)> {
        let pid = self.queue.lock().pop_front()?;
        let process_map = self.process_map.lock();
        let process = process_map.get(&pid)?;
        Some((pid, process.clone()))
    }

    fn put_back(&mut self, pid: ProcessId) {
        self.queue.lock().push_back(pid)
    }

    fn scheduler(&mut self) -> ! {
        let hartid = get_hartid();
        loop {
            trap::interrupts_on();

            // FIXME: RUST WEIRD: if i log `trap::interrupts_enabled()` here, it will be false
            // but if I use innline assembly to read `sstatus` directly, then it will be correct
            // println!("ie {:?}", trap::interrupts_enabled());

            if let Some((pid, boxed_process)) = self.pop() {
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
                    let poll_value = main_kernel_thread::run_process_for_timeslice(process);

                    // println!("[hart {}] ran pid={}", hartid, process.pid);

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
                self.put_back(pid);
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

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ProcessId(u64);
impl ProcessId {
    pub fn as_u64(&self) -> u64 {
        self.0
    }
}
impl core::fmt::Display for ProcessId {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        self.0.fmt(f)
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

fn get_next_pid() -> ProcessId {
    static mut NEXT_PID: AtomicU64 = AtomicU64::new(1);

    let next = unsafe { &NEXT_PID }.fetch_add(1, Ordering::SeqCst);
    ProcessId(next)
}

pub struct Process {
    pub pid: ProcessId,
    pub status: ProcessStatus,
    memory: vm::ProcessVirtualMemory,
    kernel_thread: KernelThread,
}
impl Process {
    #[inline]
    pub fn trapframe_ptr(&self) -> *mut Trapframe {
        self.memory.trapframe_ptr()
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
    pub fn kernel_thread(&self) -> &KernelThread {
        &self.kernel_thread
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

    let kernel_thread = KernelThread::process_kernel_thread(memory.kernel_stack_start_virt_addr());

    Process {
        pid: get_next_pid(),
        status: ProcessStatus::Runnable,
        memory,
        kernel_thread: kernel_thread,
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
