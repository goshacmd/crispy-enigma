use alloc::collections::{BTreeMap, VecDeque};
use alloc::sync::Arc;
use core::mem;
use core::ops::DerefMut;

use crate::arch::get_hartid;
use crate::memory::vm;
use crate::spinlock::Spinlock;
use crate::{exec, trap};

use super::hart_exec_state::KernelThread;
use super::process::{
    Process, ProcessId, ProcessPollResult, ProcessStatus, ProcessTerminationCause,
};
use super::worker::worker_thread;

// WIP
// TODO: kill processes on exceptions (& log?)
// TODO: smarter worker scheduling

#[derive(Copy, Clone, Debug)]
pub(super) enum ProcessCreationError {
    OutOfSlots,
}

// TODO: unify worker thread + user process representation for scheduling under smth like "task" concept

// TODO: process affinity to hart to boost performance?
// TODO: priorities?
// TODO: limit max number of processes
const INITIAL_QUEUE_CAPACITY: usize = 16;
pub(super) struct RoundRobinScheduler {
    worker_thread: Spinlock<KernelThread>,
    // TODO: RwLock might be an even better fit?
    // TODO: something lighter/more specialized than Arc?
    process_map: Spinlock<BTreeMap<ProcessId, Arc<Spinlock<Process>>>>,
    // TODO: separate task list/table from task queue (which only needs task id)
    // boxed because vecdeque moves its elements, and we want process to have a stable address (for trapframe and kernel thread context)
    // TODO: do we even need locks around the process itself, given only one hart/scheduler can hold it at a time (by popping it off the queue)
    queue: Spinlock<VecDeque<ProcessId>>, // only runnable processes end up here
}
impl RoundRobinScheduler {
    pub(super) fn new() -> RoundRobinScheduler {
        RoundRobinScheduler {
            worker_thread: Spinlock::new(
                KernelThread::new(worker_thread, vm::worker_thread_stack_start()),
                "worker thread lock",
            ),
            process_map: Spinlock::new(BTreeMap::new(), "process map"),
            queue: Spinlock::new(
                VecDeque::with_capacity(INITIAL_QUEUE_CAPACITY),
                "process queue",
            ),
        }
    }

    pub(super) fn add_process(&self, process: Process) -> Result<(), ProcessCreationError> {
        let pid = process.pid;
        self.process_map
            .lock()
            .insert(pid, Arc::new(Spinlock::new(process, "process lock")));
        self.queue_process(pid);
        Ok(())
    }

    fn pop(&self) -> Option<(ProcessId, Arc<Spinlock<Process>>)> {
        let pid = self.queue.lock().pop_front()?;
        let process_map = self.process_map.lock();
        let process = process_map.get(&pid)?;
        Some((pid, process.clone()))
    }

    fn queue_process(&self, pid: ProcessId) {
        self.queue.lock().push_back(pid)
    }

    pub(super) fn scheduler(&self, mut scheduler_ctx: exec::SchedulerCtx) -> ! {
        let hartid = get_hartid();

        let mut interrupt_pause: Option<trap::BasicInterruptPause> = None;

        loop {
            if let Some(pause) = interrupt_pause.take() {
                pause.resume();
            }

            // every other timeslice, run the worker
            // TODO: better scheduling of worker threads
            if hartid == 0 {
                let mut worker_thread = self.worker_thread.lock();
                let pause = scheduler_ctx.run_worker(&mut worker_thread);
                interrupt_pause.replace(pause);
            }

            // FIXME: RUST WEIRD: if i log `trap::interrupts_enabled()` here, it will be false
            // but if I use inline assembly to read `sstatus` directly, then it will be correct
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
                    let (pause, poll_value) = scheduler_ctx.run_process(process);
                    let old_pause = interrupt_pause.replace(pause);
                    mem::forget(old_pause);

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

                self.queue_process(pid);
            }
        }
    }
}
