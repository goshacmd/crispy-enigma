use core::cell::UnsafeCell;
use core::mem;

use crate::memory::VirtualAddress;
use crate::share::hart_local;
use crate::trap::ThreadInterruptsStatus;

use super::context_switch::{KernelThreadYieldContext, Trapframe};
use super::process::{Process, ProcessPollResult};

/// Kernel threads have their own context (callee-saved registers, sp, ra) + their own thread locals
/// Separate structs for scheduler thread & process trampoline thread
struct SchedulerThread {
    yield_context: KernelThreadYieldContext,
    interrupts_status: ThreadLocal<ThreadInterruptsStatus>,
}
impl SchedulerThread {
    const fn new() -> Self {
        SchedulerThread {
            yield_context: KernelThreadYieldContext::empty(),
            interrupts_status: ThreadLocal::new(ThreadInterruptsStatus::empty()),
        }
    }
}

// TODO: implement per-hart worker threads, might need a specialized trapframe structure
struct WorkerThread {
    pc: usize,
    sp: usize,
    yield_context: KernelThreadYieldContext,
    interrupts_status: ThreadLocal<ThreadInterruptsStatus>,
}
impl WorkerThread {
    fn new() -> Self {
        WorkerThread {
            pc: worker_entry as usize,
            sp: 0,
            yield_context: KernelThreadYieldContext::empty(),
            interrupts_status: ThreadLocal::new(ThreadInterruptsStatus::empty()),
        };
        todo!("sp");
    }

    pub fn set_pc(&mut self, pc: usize) {
        self.pc = pc;
    }
}

extern "C" fn worker_entry() -> ! {
    todo!();
    loop {}
}

pub struct ProcessTrampolineKernelThread {
    yield_context: KernelThreadYieldContext,
    interrupts_status: ThreadLocal<ThreadInterruptsStatus>,
}
impl ProcessTrampolineKernelThread {
    pub fn new(kernel_stack_start: VirtualAddress) -> Self {
        ProcessTrampolineKernelThread {
            yield_context: KernelThreadYieldContext::with_ra_and_sp(
                process_kernel_thread::switch_to_user_mode,
                kernel_stack_start,
            ),
            interrupts_status: ThreadLocal::new(ThreadInterruptsStatus::empty()),
        }
    }
}

/// Holds data that is meant to be shared between threads on the same hart, as a form of inter-thread communication
/// (e.g. between the scheduler thread and kernel thread in user process)
struct InterThreadCell<T: Sync> {
    inner: UnsafeCell<T>,
}
impl<T: Sync> InterThreadCell<T> {
    pub const fn new(initial: T) -> Self {
        InterThreadCell {
            inner: UnsafeCell::new(initial),
        }
    }

    /// Returns previous value and replaces cell contents with `new_val`
    pub fn replace(&self, new_val: T) -> T {
        mem::replace(unsafe { &mut *self.inner.get() }, new_val)
    }

    /// Replaces cell contents and drops previous value
    pub fn set(&self, new_val: T) {
        let old = self.replace(new_val);
        drop(old);
    }
}
impl<T: Sync + Copy> InterThreadCell<T> {
    /// Returns a copy
    pub fn get(&self) -> T {
        unsafe { *self.inner.get() }
    }
}

/// Represents data that is local to a thread and that can only be changed by the thread
pub struct ThreadLocal<T> {
    inner: UnsafeCell<T>,
}
impl<T> ThreadLocal<T> {
    pub const fn new(initial: T) -> Self {
        ThreadLocal {
            inner: UnsafeCell::new(initial),
        }
    }

    /// While running on a given thread, values of thread locals are supposed to be read & modified with a `with` block,
    /// which provides an exclusive reference to the inner value
    pub fn with<F, R>(&self, f: F) -> R
    where
        F: FnOnce(&mut T) -> R,
    {
        let val_ref = unsafe { &mut *self.inner.get() };
        f(val_ref)
    }

    /// Get a shared reference to the inner value, meant to be used by inter-thread code (such as the context-switching logic)
    fn get(&self) -> &T {
        unsafe { &*self.inner.get() }
    }
}
// TODO: un-impl Send & Sync for ThreadLocal<T>

/// Represents the current status of a hart, which includes:
/// 1) saved thread context of main (scheduler) kernel thread, which there is only one per hart
/// 2) the task (process) that is currently being executed, if any
struct HartExecutionState {
    current: InterThreadCell<CurrentExecutionState>,
    // each hart has its own scheduler thread that is never moved to other harts
    scheduler_thread: SchedulerThread,
    worker_thread: WorkerThread,
}
impl HartExecutionState {
    const fn new() -> Self {
        HartExecutionState {
            current: InterThreadCell::new(CurrentExecutionState::Scheduler),
            worker_thread: WorkerThread::new(),
            scheduler_thread: SchedulerThread::new(),
        }
    }

    /// Resets current hart status and returns poll result.
    /// Will panic if there was no current process that has set its poll result previously
    fn pop_process_poll_result(&self) -> ProcessPollResult {
        let prev = self.current.replace(CurrentExecutionState::Scheduler);
        match prev {
            CurrentExecutionState::ProcessPollDone(poll_result) => poll_result,
            _ => panic!("No current yielded process"),
        }
    }

    fn put_process(&self, process_ptr: *mut Process) {
        self.current
            .set(CurrentExecutionState::ProcessRunning(process_ptr));
    }

    fn set_poll_result(&self, poll_result: ProcessPollResult) {
        self.current
            .set(CurrentExecutionState::ProcessPollDone(poll_result));
    }

    fn current_process_ptr(&self) -> Option<*mut Process> {
        self.current.get().current_process_ptr()
    }

    fn is_running_process(&self) -> bool {
        self.current.get().current_process_ptr().is_some()
    }

    fn put_worker(&self) {
        self.current.set(CurrentExecutionState::Worker);
    }

    fn pop_worker(&self) {
        self.current.set(CurrentExecutionState::Scheduler);
    }

    fn get_worker_ptr(&self) -> *mut WorkerThread {
        &self.worker_thread as *const _ as *mut _
    }

    fn is_running_worker(&self) -> bool {
        match self.current.get() {
            CurrentExecutionState::Worker => true,
            _ => false,
        }
    }

    #[inline]
    fn get_scheduler_kernel_thread_yield_context_ptr(&self) -> *mut KernelThreadYieldContext {
        &self.scheduler_thread.yield_context as *const _ as *mut _
    }

    #[inline]
    fn get_worker_kernel_thread_yield_context_ptr(&self) -> *mut KernelThreadYieldContext {
        &self.worker_thread.yield_context as *const _ as *mut _
    }

    #[inline]
    fn get_current_process_kernel_thread_context_ptr(&self) -> *mut KernelThreadYieldContext {
        let process_ptr = self.current_process_ptr().expect("no current process");
        unsafe { &(&*process_ptr).kernel_trampoline_thread().yield_context as *const _ as *mut _ }
    }
}
unsafe impl Sync for HartExecutionState {}

#[derive(Clone, Copy, Debug)]
enum CurrentExecutionState {
    /// no process or thread is currently running on the hart - which means the main (scheduler) thread is currently active
    Scheduler,
    // hart worker thread is currently running on the hart
    Worker,
    /// a process is currently running on the hart (either in user mode or its kernel thread)
    // TODO: replace pointer to process with ref, maybe?
    ProcessRunning(*mut Process),
    /// a process is done running for the timeslice, and ProcessPollResult represents information about latest execution status of the process
    /// (such as whether it needs to be scheduled again, wait on something, has exited, etc)
    ProcessPollDone(ProcessPollResult),
}
impl CurrentExecutionState {
    fn current_process_ptr(&self) -> Option<*mut Process> {
        match self {
            CurrentExecutionState::ProcessRunning(process_ptr) => Some(*process_ptr),
            _ => None,
        }
    }
}
unsafe impl Sync for CurrentExecutionState {}

/// Utilities that make sense on any kernel thread
pub mod current_thread {
    use super::{
        get_current_hart_exec_state, CurrentExecutionState, ThreadInterruptsStatus, ThreadLocal,
    };

    // 'static within current thread's execution context, since it exists as long as the thread dose
    pub fn get_current_thread_interrupts_status() -> &'static ThreadLocal<ThreadInterruptsStatus> {
        let exec_state = get_current_hart_exec_state();
        match exec_state.current.get() {
            CurrentExecutionState::ProcessRunning(process_ptr) => {
                &unsafe { &*process_ptr }
                    .kernel_trampoline_thread()
                    .interrupts_status
            }
            _ => &exec_state.scheduler_thread.interrupts_status,
        }
    }

    pub fn is_running_process() -> bool {
        let exec_state = get_current_hart_exec_state();
        exec_state.is_running_process()
    }
}

/// Utilities that only make sense when we're on the main kernel thread (scheduler)
pub mod scheduler_thread {
    use core::sync::atomic::{fence, Ordering};

    use crate::memory::vm;
    use crate::trap::interrupts_off;

    use super::super::context_switch::yield_hart_to_kernel_thread;
    use super::{current_thread, get_current_hart_exec_state, Process, ProcessPollResult};

    /// Will return once process kernel thread yields
    unsafe fn switch_to_process_kernel_thread() {
        let exec_state = get_current_hart_exec_state();
        let scheduler_thread_context = exec_state.get_scheduler_kernel_thread_yield_context_ptr();
        let process_thread_context = exec_state.get_current_process_kernel_thread_context_ptr();

        fence(Ordering::SeqCst);
        yield_hart_to_kernel_thread(scheduler_thread_context, process_thread_context);
        fence(Ordering::SeqCst);
    }

    fn with_process<F>(process_ptr: *mut Process, f: F) -> ProcessPollResult
    where
        F: Fn() -> (),
    {
        let exec_state = get_current_hart_exec_state();
        exec_state.put_process(process_ptr);
        // TODO: asid management
        vm::activate_process_page_table(unsafe { &*process_ptr }); // switch to process page table

        f();

        let poll_result = exec_state.pop_process_poll_result();
        vm::activate_kernel_page_table();
        poll_result
    }

    pub fn run_process_for_timeslice(process_ptr: *mut Process) -> ProcessPollResult {
        interrupts_off();

        current_thread::get_current_thread_interrupts_status().with(|int_status| {
            if int_status.num_pauses > 1 {
                println!("scheduler thread cannot hold more than one lock (for process itself) across context switches, found: {} locks", int_status.num_pauses);
                loop {}
            }
        });

        with_process(process_ptr, || {
            unsafe { switch_to_process_kernel_thread() };
        })
    }
}

/// Utilities that only make sense when we're in process kernel thread
pub mod process_kernel_thread {
    use core::arch::asm;
    use core::sync::atomic::{fence, Ordering};

    use crate::kernel::get_hartid;
    use crate::memory::VirtualAddress;
    use crate::riscv::s_csr;
    use crate::trap::{
        activate_user_process_interrupt_handler, interrupts_enabled, interrupts_off,
    };

    use super::super::context_switch::{
        supervisor_to_user_switch_and_sret, yield_hart_to_kernel_thread, Trapframe,
    };
    use super::{current_thread, get_current_hart_exec_state, Process, ProcessPollResult};

    pub fn get_current_process_ptr() -> *mut Process {
        let exec_state = get_current_hart_exec_state();
        exec_state
            .current_process_ptr()
            .expect("no current process")
    }

    /// When main thread runs this process thread again, execution will resume after `switch_to_scheduler_thread` callsite
    unsafe fn switch_to_scheduler_thread(poll_result: ProcessPollResult) {
        let exec_state = get_current_hart_exec_state();
        let scheduler_thread_context = exec_state.get_scheduler_kernel_thread_yield_context_ptr();
        let process_thread_context = exec_state.get_current_process_kernel_thread_context_ptr();

        exec_state.set_poll_result(poll_result);

        fence(Ordering::SeqCst);
        yield_hart_to_kernel_thread(process_thread_context, scheduler_thread_context);
        fence(Ordering::SeqCst);
    }

    pub fn yield_to_main(poll_result: ProcessPollResult) {
        if interrupts_enabled() {
            panic!("switch to main interruptable");
        }

        current_thread::get_current_thread_interrupts_status().with(|int_status| {
            // FIXME: RUST WEIRD: weirdly, this does not seem to work properly, try this:
            // println!(
            //     "i {:?}, {:?}",
            //     int_status.num_pauses,
            //     int_status.num_pauses != 0
            // );
            // prints "1, true" and yet the conditional branch does not run
            if int_status.num_pauses > 0 {
                println!("process kernel thread cannot hold any locks across switches to main thread, found: {} locks", int_status.num_pauses);
                loop {}
            }
        });

        unsafe { switch_to_scheduler_thread(poll_result) };
    }

    pub fn switch_to_user_mode() -> ! {
        // interrupt handling will resume once we're in user mode
        interrupts_off();
        // while in user mode, use a different interrupt handler
        activate_user_process_interrupt_handler();
        // return to user mode with interrupts enabled
        s_csr::set_sstatus(s_csr::sstatus().set_spp(s_csr::SPP::User).set_spie(true));

        let process_ptr = get_current_process_ptr();

        let kernel_sp: VirtualAddress;
        let trapframe: *mut Trapframe;
        unsafe {
            kernel_sp = (*process_ptr).memory().kernel_stack_start_virt_addr();
            trapframe = (*process_ptr).trapframe_ptr();
        }

        // set program counter
        s_csr::set_sepc(unsafe { (*trapframe).pc as u64 });
        // set kernel attrs
        unsafe {
            (*trapframe).hartid = get_hartid() as usize;
            (*trapframe).kernel_thread_sp = kernel_sp.as_usize();
        }

        unsafe {
            asm!(supervisor_to_user_switch_and_sret!());
        }

        loop {}
    }
}

// one per hart
hart_local! {
    static ref HART_EXECUTION_STATE: HartExecutionState = HartExecutionState::new();
}
// `HART_EXECUTION_STATES` is not meant to be used directly, but via this getter fn
#[inline]
fn get_current_hart_exec_state() -> &'static HartExecutionState {
    &HART_EXECUTION_STATE.get()
}
