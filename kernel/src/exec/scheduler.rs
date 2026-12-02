use alloc::boxed::Box;
use alloc::collections::{BTreeMap, VecDeque};
use alloc::sync::Arc;

use crate::arch::get_hartid;
use crate::exec;
use crate::memory::vm;
use crate::spinlock::Spinlock;

use super::hart::KernelThreadRunnable;
use super::process::{Process, ProcessId, ProcessPollResult, ProcessTerminationCause};
use super::worker::worker_thread;

// WIP
// TODO: kill processes on exceptions (& log?)
// TODO: smarter worker scheduling

#[derive(Copy, Clone, Debug)]
pub(super) enum ProcessCreationError {
    OutOfSlots,
}

struct KernelThread {
    state: KernelThreadState,
}

impl KernelThread {
    fn claim_runnable(&mut self) -> Box<KernelThreadRunnable> {
        self.try_claim_runnable()
            .expect("kernel worker thread already running, cannot claim")
    }

    fn try_claim_runnable(&mut self) -> Option<Box<KernelThreadRunnable>> {
        match self.state {
            KernelThreadState::Running { on_hart: _ } => None,
            KernelThreadState::Runnable { inner: _ } => {
                match core::mem::replace(
                    &mut self.state,
                    KernelThreadState::Running {
                        on_hart: get_hartid(),
                    },
                ) {
                    KernelThreadState::Runnable { inner } => Some(inner),
                    KernelThreadState::Running { on_hart: _ } => unreachable!(),
                }
            }
        }
    }

    fn reclaim(&mut self, runnable: Box<KernelThreadRunnable>) {
        assert!(
            matches!(self.state, KernelThreadState::Running { on_hart: _ }),
            "kernel worker thread not running on this hart, cannot reclaim"
        );
        self.state = KernelThreadState::Runnable { inner: runnable };
    }
}

enum KernelThreadState {
    Runnable { inner: Box<KernelThreadRunnable> },
    Running { on_hart: u8 },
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
        let worker_thread_runnable =
            KernelThreadRunnable::new(worker_thread, vm::worker_thread_stack_start());

        RoundRobinScheduler {
            worker_thread: Spinlock::new(
                KernelThread {
                    state: KernelThreadState::Runnable {
                        inner: Box::new(worker_thread_runnable),
                    },
                },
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

        loop {
            // every other timeslice, run the worker, on whichever hart is free
            let maybe_worker_runnable = {
                let mut worker_thread = self.worker_thread.lock();
                worker_thread.try_claim_runnable()
            };
            if let Some(mut worker_runnable) = maybe_worker_runnable {
                scheduler_ctx.run_worker(&mut worker_runnable);
                self.worker_thread.lock().reclaim(worker_runnable);
            }

            // FIXME: RUST WEIRD: if i log `trap::interrupts_enabled()` here, it will be false
            // but if I use inline assembly to read `sstatus` directly, then it will be correct
            // println!("ie {:?}", trap::interrupts_enabled());

            if let Some((pid, boxed_process)) = self.pop() {
                {
                    // this should unlock immediately since process is popped off the queue, so no other scheduler should have it
                    let mut process = boxed_process.lock();
                    let _pid = process.pid;
                    // println!("[hart {}] running pid={}", hartid, pid);
                    let mut runnable = process.claim_runnable();
                    drop(process);

                    let poll_value = scheduler_ctx.run_process(&mut runnable);

                    // println!("[hart {}] ran pid={}", hartid, pid);

                    let mut process = boxed_process.lock();

                    match poll_value {
                        ProcessPollResult::Pending => {
                            process.reclaim(runnable);
                        }
                        ProcessPollResult::Completed(exit_code) => {
                            process.mark_dead(ProcessTerminationCause::Exit(exit_code));
                            println!(
                                "[hart {}] process pid={} exited with code {}",
                                hartid, process.pid, exit_code
                            );
                            // skip requeuing a dead process
                            continue;
                        }
                        ProcessPollResult::Failed(exc) => {
                            process.mark_dead(ProcessTerminationCause::Fault(exc));
                            println!(
                                "[hart {}] process pid={} terminated for {:?}",
                                hartid, process.pid, exc
                            );
                            // skip requeuing a dead process
                            continue;
                        }
                    }
                }

                self.queue_process(pid);
            }
        }
    }
}
