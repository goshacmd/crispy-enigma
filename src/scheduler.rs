use alloc::collections::{BTreeMap, VecDeque};
use alloc::sync::Arc;
use core::mem::MaybeUninit;
use core::ops::DerefMut;

use crate::exec::main_kernel_thread;
use crate::kernel::get_hartid;
use crate::process::{
    create_process, Process, ProcessId, ProcessPollResult, ProcessStatus, ProcessTerminationCause,
};
use crate::program_loader;
use crate::spinlock::Spinlock;
use crate::trap;

// WIP
// TODO: kill processes on exceptions (& log?)

static mut SCHEDULER: MaybeUninit<RoundRobinScheduler> = MaybeUninit::uninit();
fn get_scheduler() -> &'static mut RoundRobinScheduler {
    unsafe { SCHEDULER.assume_init_mut() }
}

pub fn init() {
    let scheduler = RoundRobinScheduler::new();
    unsafe { SCHEDULER.write(scheduler) };
    let scheduler = get_scheduler();

    let (test_program_addr1, test_program_size1) = program_loader::load_test_program1();
    scheduler
        .add_process(create_process(test_program_addr1, test_program_size1))
        .expect("could not schedule test program 1");

    let (test_program_addr2, test_program_size2) = program_loader::load_test_program2();
    scheduler
        .add_process(create_process(test_program_addr2, test_program_size2))
        .expect("could not schedule test program 2");
}

pub fn scheduler() -> ! {
    let scheduler = get_scheduler();

    scheduler.scheduler();
}

#[derive(Copy, Clone, Debug)]
pub enum ProcessCreationError {
    OutOfSlots,
}

// TODO: process affinity to hart to boost performance?
// TODO: priorities?
// TODO: limit max number of processes
const INITIAL_QUEUE_CAPACITY: usize = 16;
pub struct RoundRobinScheduler {
    // TODO: spinlock
    // TODO: RwLock might be an even better fit?
    // TODO: something lighter/more specialized than Arc?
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

    pub fn add_process(&mut self, process: Process) -> Result<(), ProcessCreationError> {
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

    pub fn scheduler(&mut self) -> ! {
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
