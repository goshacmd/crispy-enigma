use core::cell::UnsafeCell;
use core::mem;
use core::sync::atomic::{compiler_fence, AtomicBool, Ordering};

use crate::memory::VirtualAddress;
use crate::trap::{
    activate_kernel_interrupt_handler, stop_hart_if_panicked, ThreadInterruptsStatus,
};

use super::context_switch::{self, CPURegisters, KernelThreadYieldContext, Trapframe};
use super::process::{Process, ProcessPollResult};
use super::Hart;

// TODO: let threads finish + return values

/// Kernel threads have their own context (callee-saved registers, sp, ra) + their own thread locals
/// Separate structs for scheduler thread, worker thread, & process trampoline thread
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

pub struct KernelThread {
    // kernel threads are supposed to run forever, and never quit
    entry: fn() -> !,
    trapframe: Trapframe,
    trampoline_context: KernelThreadYieldContext,
    interrupts_status: ThreadLocal<ThreadInterruptsStatus>,
}
impl KernelThread {
    pub fn new(entry: fn() -> !, stack_start: VirtualAddress) -> Self {
        KernelThread {
            entry,
            trapframe: Trapframe::with_pc_and_sp(
                (kernel_thread::thread_start as *const ()).expose_provenance(),
                // keep 128 bytes on the stack for trampoline
                // FIXME: can this be avoided?
                stack_start.as_usize() - 128,
            ),
            trampoline_context: KernelThreadYieldContext::with_ra_and_sp(
                kernel_thread::switch_to_kernel_thread_first_time,
                stack_start,
            ),
            interrupts_status: ThreadLocal::new(ThreadInterruptsStatus::empty()),
        }
    }

    pub fn trapframe_ptr(&self) -> *mut Trapframe {
        &self.trapframe as *const _ as *mut _
    }
}
unsafe impl Sync for KernelThread {}

pub struct ProcessTrampolineKernelThread {
    stack_start: VirtualAddress,
    yield_context: KernelThreadYieldContext,
    interrupts_status: ThreadLocal<ThreadInterruptsStatus>,
}
impl ProcessTrampolineKernelThread {
    pub fn new(kernel_stack_start: VirtualAddress) -> Self {
        ProcessTrampolineKernelThread {
            stack_start: kernel_stack_start,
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
    const fn new(initial: T) -> Self {
        InterThreadCell {
            inner: UnsafeCell::new(initial),
        }
    }

    /// Returns previous value and replaces cell contents with `new_val`
    fn replace(&self, new_val: T) -> T {
        mem::replace(unsafe { &mut *self.inner.get() }, new_val)
    }

    /// Replaces cell contents and drops previous value
    fn set(&self, new_val: T) {
        let old = self.replace(new_val);
        drop(old);
    }
}
impl<T: Sync + Copy> InterThreadCell<T> {
    /// Returns a copy
    fn get(&self) -> T {
        unsafe { *self.inner.get() }
    }
}

/// Represents data that is local to a thread and that can only be changed by the thread
pub struct ThreadLocal<T> {
    inner: UnsafeCell<T>,
}
impl<T> ThreadLocal<T> {
    const fn new(initial: T) -> Self {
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
pub(super) struct HartExecutionState {
    current: InterThreadCell<CurrentExecutionState>,
    // each hart has its own scheduler thread that is never moved to other harts
    scheduler_thread: SchedulerThread,
    is_in_interrupt_handler: AtomicBool,
}
impl HartExecutionState {
    pub(super) const fn new() -> Self {
        HartExecutionState {
            current: InterThreadCell::new(CurrentExecutionState::Scheduler),
            scheduler_thread: SchedulerThread::new(),
            is_in_interrupt_handler: AtomicBool::new(false),
        }
    }

    /// Resets current hart status and returns poll result.
    /// Will panic if there was no current process that has set its poll result previously
    fn pop_process(&self) -> ProcessPollResult {
        let prev = self.current.replace(CurrentExecutionState::Scheduler);
        match prev {
            CurrentExecutionState::Process(ExecutingProcess::PollDone(poll_result)) => poll_result,
            _ => panic!("No current yielded process, found: {:?}", prev),
        }
    }

    fn put_process(&self, process_ptr: *mut Process) {
        self.current
            .set(CurrentExecutionState::Process(ExecutingProcess::Running(
                process_ptr,
            )));
    }

    fn set_poll_result(&self, poll_result: ProcessPollResult) {
        self.current
            .set(CurrentExecutionState::Process(ExecutingProcess::PollDone(
                poll_result,
            )));
    }

    fn current_process_ptr(&self) -> Option<*mut Process> {
        self.current.get().current_process_ptr()
    }

    fn is_running_process(&self) -> bool {
        self.current.get().current_process_ptr().is_some()
    }

    fn put_kernel_thread(&self, kernel_thread_ptr: *mut KernelThread) {
        self.current
            .set(CurrentExecutionState::Kernel(ExecutingThread::Running(
                kernel_thread_ptr,
            )));
    }

    fn pop_kernel_thread(&self) {
        let prev = self.current.replace(CurrentExecutionState::Scheduler);
        assert!(
            matches!(
                prev,
                CurrentExecutionState::Kernel(ExecutingThread::Running(_))
            ),
            "expected running kernel thread, found: {:?}",
            prev
        );
    }

    fn current_kernel_thread_ptr(&self) -> Option<*mut KernelThread> {
        self.current.get().current_kernel_thread_ptr()
    }

    fn is_running_kernel_thread(&self) -> bool {
        self.current.get().current_kernel_thread_ptr().is_some()
    }

    #[inline]
    fn get_scheduler_kernel_thread_yield_context_ptr(&self) -> *mut KernelThreadYieldContext {
        &self.scheduler_thread.yield_context as *const _ as *mut _
    }

    #[inline]
    fn get_current_kernel_thread_yield_context_ptr(&self) -> *const KernelThreadYieldContext {
        let kernel_thread_ptr = self
            .current_kernel_thread_ptr()
            .expect("no current kernel thread");
        unsafe { &(&*kernel_thread_ptr).trampoline_context as *const _ as *mut _ }
    }

    #[inline]
    fn get_current_process_kernel_thread_context_ptr(&self) -> *const KernelThreadYieldContext {
        let process_ptr = self.current_process_ptr().expect("no current process");
        unsafe { &(&*process_ptr).kernel_trampoline_thread().yield_context as *const _ }
    }

    pub(super) fn get_current_thread_interrupts_status(
        &self,
    ) -> &'static ThreadLocal<ThreadInterruptsStatus> {
        current_thread::get_current_thread_interrupts_status()
    }

    #[inline]
    pub(super) fn is_in_interrupt_handler(&self) -> bool {
        let in_handler = self.is_in_interrupt_handler.load(Ordering::Relaxed);
        compiler_fence(Ordering::SeqCst);
        in_handler
    }

    #[inline]
    fn mark_interrupt_handler_entry(&self) {
        self.is_in_interrupt_handler.store(true, Ordering::Relaxed);
        compiler_fence(Ordering::SeqCst);
    }

    #[inline]
    fn mark_interrupt_handler_exit(&self) {
        self.is_in_interrupt_handler.store(false, Ordering::Relaxed);
        compiler_fence(Ordering::SeqCst);
    }
}
unsafe impl Sync for HartExecutionState {}

#[derive(Clone, Copy, Debug)]
enum ExecutingProcess {
    /// a process is currently running on the hart
    // TODO: replace pointer to process with ref, maybe?
    Running(*mut Process),
    /// a process is done running for the timeslice, and ProcessPollResult represents information about latest execution status of the process
    /// (such as whether it needs to be scheduled again, wait on something, has exited, etc)
    PollDone(ProcessPollResult),
}

#[derive(Clone, Copy, Debug)]
enum ExecutingThread {
    Running(*mut KernelThread),
}

// TODO: unify kernel thread & user process representation here under smth like "task" concept
#[derive(Clone, Copy, Debug)]
enum CurrentExecutionState {
    /// no process or thread is currently running on the hart - which means the main (scheduler) thread is currently active
    Scheduler,
    /// hart worker thread is currently running on the hart
    Kernel(ExecutingThread),
    /// a process is currently running on the hart
    Process(ExecutingProcess),
}
impl CurrentExecutionState {
    fn current_process_ptr(&self) -> Option<*mut Process> {
        match self {
            CurrentExecutionState::Process(ExecutingProcess::Running(process_ptr)) => {
                Some(*process_ptr)
            }
            _ => None,
        }
    }

    fn current_kernel_thread_ptr(&self) -> Option<*mut KernelThread> {
        match self {
            CurrentExecutionState::Kernel(ExecutingThread::Running(kernel_thread_ptr)) => {
                Some(*kernel_thread_ptr)
            }
            _ => None,
        }
    }
}
unsafe impl Sync for CurrentExecutionState {}

/// Utilities that make sense on any kernel thread
mod current_thread {
    use super::super::get_hart;
    use super::{
        CurrentExecutionState, ExecutingProcess, ExecutingThread, ThreadInterruptsStatus,
        ThreadLocal,
    };

    // 'static within current thread's execution context, since it exists as long as the thread dose
    pub fn get_current_thread_interrupts_status() -> &'static ThreadLocal<ThreadInterruptsStatus> {
        let exec_state = &get_hart().execution_state; // FIXME
        match exec_state.current.get() {
            CurrentExecutionState::Process(ExecutingProcess::Running(process_ptr)) => {
                &unsafe { &*process_ptr }
                    .kernel_trampoline_thread()
                    .interrupts_status
            }
            CurrentExecutionState::Kernel(ExecutingThread::Running(kernel_thread_ptr)) => {
                &unsafe { &*kernel_thread_ptr }.interrupts_status
            }
            _ => &exec_state.scheduler_thread.interrupts_status,
        }
    }
}

pub struct SchedulerCtx {
    hart: &'static Hart,
}

impl SchedulerCtx {
    pub(super) unsafe fn new(hart: &'static Hart) -> Self {
        SchedulerCtx { hart }
    }

    pub(super) fn run_worker(&mut self, kernel_thread: &mut KernelThread) {
        unsafe {
            scheduler_thread::run_worker_thread_for_timeslice(self.hart, kernel_thread as *mut _)
        }
    }

    pub(super) fn run_process(&mut self, process: &mut Process) -> ProcessPollResult {
        unsafe { scheduler_thread::run_process_for_timeslice(self.hart, process as *mut _) }
    }
}

pub struct SchedulerTrapCtx<'a> {
    hart: &'a Hart,
}

impl<'a> SchedulerTrapCtx<'a> {
    pub(super) unsafe fn enter(hart: &'a Hart) -> Self {
        hart.execution_state.mark_interrupt_handler_entry();
        // no need to activate kernel trap handler
        stop_hart_if_panicked();
        SchedulerTrapCtx { hart }
    }

    pub(super) fn resume_kernel(self, regs: *mut CPURegisters) -> ! {
        self.hart.execution_state.mark_interrupt_handler_exit();
        unsafe {
            context_switch::restore_kernel_registers_and_sret(regs);
        }
    }
}

impl<'a> Drop for SchedulerTrapCtx<'a> {
    fn drop(&mut self) {
        panic!("kernel scheduler trap state must be transitioned into another");
    }
}

pub struct KernelThreadTrapCtx<'a> {
    hart: &'a Hart,
}

impl<'a> KernelThreadTrapCtx<'a> {
    pub(super) unsafe fn enter(hart: &'a Hart) -> Self {
        hart.execution_state.mark_interrupt_handler_entry();
        activate_kernel_interrupt_handler();
        stop_hart_if_panicked();
        KernelThreadTrapCtx { hart }
    }

    pub(super) fn get_kernel_thread(&self) -> *mut KernelThread {
        kernel_thread::get_current_kernel_thread()
    }

    pub(super) fn switch_to_scheduler(self) -> ! {
        self.hart.execution_state.mark_interrupt_handler_exit();
        unsafe {
            kernel_thread::switch_to_scheduler_thread();
        }
    }

    pub(super) fn switch_to_kernel_thread(self) -> ! {
        self.hart.execution_state.mark_interrupt_handler_exit();
        // FIXME: this could just be restore_kernel_registers_and_sret(&(*tf).regs as *const _);
        // but is that wanted? doesn't seem to work for user processes, might as well do the same for consistency
        unsafe {
            kernel_thread::switch_to_kernel_thread_first_time();
        }
    }
}

impl<'a> Drop for KernelThreadTrapCtx<'a> {
    fn drop(&mut self) {
        panic!("kernel thread trap state must be transitioned into another");
    }
}

pub struct UserProcessKernelThreadTrapCtx<'a> {
    hart: &'a Hart,
}

impl<'a> UserProcessKernelThreadTrapCtx<'a> {
    pub(super) unsafe fn enter(hart: &'a Hart) -> Self {
        hart.execution_state.mark_interrupt_handler_entry();
        activate_kernel_interrupt_handler();
        stop_hart_if_panicked();
        UserProcessKernelThreadTrapCtx { hart }
    }

    pub(super) fn get_process_ptr(&self) -> *mut Process {
        process_kernel_thread::get_current_process_ptr()
    }

    pub(super) fn switch_to_scheduler(self, poll_result: ProcessPollResult) -> ! {
        self.hart.execution_state.mark_interrupt_handler_exit();
        // TODO: clean up process memory on Completed or Failed
        // return to scheduler — not using yield_to_scheduler because we do not want the process to change status to runnable
        unsafe {
            process_kernel_thread::switch_to_main(poll_result);
        }
    }

    pub(super) fn switch_to_user(self) -> ! {
        self.hart.execution_state.mark_interrupt_handler_exit();
        // FIXME: why can't this just be restore_kernel_registers_and_sret?
        unsafe {
            process_kernel_thread::switch_to_user_mode();
        }
    }
}

impl<'a> Drop for UserProcessKernelThreadTrapCtx<'a> {
    fn drop(&mut self) {
        panic!("user process kernel thread trap state must be transitioned into another");
    }
}

/// Utilities that only make sense when we're on the main kernel thread (scheduler)
mod scheduler_thread {
    use core::sync::atomic::{fence, Ordering};

    use crate::memory::vm;
    use crate::trap::interrupts_off;

    use super::super::context_switch::yield_hart_to_kernel_thread;
    use super::super::Hart;
    use super::{current_thread, KernelThread, Process, ProcessPollResult};

    /// Will return once process kernel thread yields
    unsafe fn switch_to_user_process(hart: &Hart) {
        let exec_state = &hart.execution_state; // FIXME
        let scheduler_thread_context = exec_state.get_scheduler_kernel_thread_yield_context_ptr();
        let process_thread_context = exec_state.get_current_process_kernel_thread_context_ptr();

        fence(Ordering::SeqCst);
        yield_hart_to_kernel_thread(scheduler_thread_context, process_thread_context);
        fence(Ordering::SeqCst);
    }

    /// Will return once kernel thread yields
    unsafe fn switch_to_kernel_thread(hart: &Hart) {
        let exec_state = &hart.execution_state; // FIXME
        let scheduler_thread_context = exec_state.get_scheduler_kernel_thread_yield_context_ptr();
        let kernel_thread_context = exec_state.get_current_kernel_thread_yield_context_ptr();

        fence(Ordering::SeqCst);
        yield_hart_to_kernel_thread(scheduler_thread_context, kernel_thread_context);
        fence(Ordering::SeqCst);
    }

    fn with_process<F>(hart: &Hart, process_ptr: *mut Process, f: F) -> ProcessPollResult
    where
        F: FnOnce() -> (),
    {
        let exec_state = &hart.execution_state; // FIXME
        exec_state.put_process(process_ptr);
        // TODO: asid management
        vm::activate_process_page_table(unsafe { &*process_ptr }); // switch to process page table

        f();

        let poll_result = exec_state.pop_process();
        vm::activate_kernel_page_table();
        poll_result
    }

    fn with_kernel_thread<F>(hart: &Hart, kernel_thread_ptr: *mut KernelThread, f: F)
    where
        F: FnOnce() -> (),
    {
        let hart_exec = &hart.execution_state; // FIXME
        hart_exec.put_kernel_thread(kernel_thread_ptr);

        f();

        hart_exec.pop_kernel_thread();
    }

    pub(super) unsafe fn run_process_for_timeslice(
        hart: &Hart,
        process_ptr: *mut Process,
    ) -> ProcessPollResult {
        interrupts_off();

        current_thread::get_current_thread_interrupts_status().with(|int_status| {
            let num_pauses = int_status.num_pauses;
            if num_pauses > 1 {
                panic!("scheduler thread cannot hold more than one lock (for process itself) across context switches, found: {} locks", num_pauses);
            }
        });

        with_process(hart, process_ptr, || {
            unsafe { switch_to_user_process(hart) };
        })
    }

    pub(super) unsafe fn run_worker_thread_for_timeslice(
        hart: &Hart,
        kernel_thread_ptr: *mut KernelThread,
    ) {
        interrupts_off();

        // TODO: is this needed in case of worker threads?
        current_thread::get_current_thread_interrupts_status().with(|int_status| {
            let num_pauses = int_status.num_pauses;
            if num_pauses > 1 {
                panic!("scheduler thread cannot hold more than one lock (for thread struct itself) across context switches, found: {} locks", num_pauses);
            }
        });

        with_kernel_thread(hart, kernel_thread_ptr, || {
            switch_to_kernel_thread(hart);
        })
    }
}

mod kernel_thread {
    use core::sync::atomic::{fence, Ordering};

    use crate::riscv::s_csr;
    use crate::trap::{activate_kernel_thread_interrupt_handler, interrupts_off};

    use super::super::context_switch::{restore_kernel_registers_and_sret, restore_kernel_thread};
    use super::super::get_hart;
    use super::KernelThread;

    /// When main thread runs this process thread again, execution will resume after `switch_to_scheduler_thread` callsite
    pub(in super::super) unsafe fn switch_to_scheduler_thread() -> ! {
        let exec_state = &get_hart().execution_state; // FIXME
        let scheduler_thread_context = exec_state.get_scheduler_kernel_thread_yield_context_ptr();

        // no need to exec_state.pop_kernel_thread() — already in kernel thread

        fence(Ordering::SeqCst);
        restore_kernel_thread(scheduler_thread_context);
        fence(Ordering::SeqCst);
        unreachable!();
    }

    // TODO: make private
    pub(in super::super) fn get_current_kernel_thread() -> *mut KernelThread {
        let exec_state = &get_hart().execution_state; // FIXME
        let kernel_thread = exec_state
            .current
            .get()
            .current_kernel_thread_ptr()
            .expect("no current kernel thread");
        kernel_thread
    }

    pub(in super::super) unsafe fn switch_to_kernel_thread_first_time() -> ! {
        interrupts_off();

        activate_kernel_thread_interrupt_handler();

        // return to supervisor mode with interrupts enabled
        s_csr::set_sstatus(
            s_csr::sstatus()
                .set_spp(s_csr::SPP::Supervisor)
                .set_spie(true),
        );

        let thread_ptr = get_current_kernel_thread();

        let pc = unsafe { (*thread_ptr).trapframe.pc };
        // set program counter to kernel thread entry
        s_csr::set_sepc(pc as u64);

        restore_kernel_registers_and_sret(&(*thread_ptr).trapframe.regs);
    }

    pub(super) extern "C" fn thread_start() -> ! {
        let thread_ptr = get_current_kernel_thread();
        unsafe {
            let entry_fn = (*thread_ptr).entry;
            entry_fn();
        }
        #[allow(unreachable_code)]
        {
            panic!("kernel threads are not supposed to finish");
        }
        // TODO: allow threads to finish instead of running forever
    }
}

/// Utilities that only make sense when we're in process kernel thread
mod process_kernel_thread {
    use core::sync::atomic::{fence, Ordering};

    use crate::riscv::s_csr;
    use crate::trap::{
        activate_user_process_interrupt_handler, interrupts_enabled, interrupts_off,
    };

    use super::super::context_switch::{
        restore_kernel_thread, restore_user_registers_and_sret, Trapframe,
    };
    use super::super::get_hart;
    use super::{current_thread, Process, ProcessPollResult};

    pub(in super::super) fn get_current_process_ptr() -> *mut Process {
        let exec_state = &get_hart().execution_state; // FIXME
        exec_state
            .current_process_ptr()
            .expect("no current process")
    }

    /// When main thread runs this process thread again, execution will resume after `switch_to_scheduler_thread` callsite
    unsafe fn switch_to_scheduler_thread(poll_result: ProcessPollResult) {
        let exec_state = &get_hart().execution_state; // FIXME
        let scheduler_thread_context = exec_state.get_scheduler_kernel_thread_yield_context_ptr();

        exec_state.set_poll_result(poll_result);

        fence(Ordering::SeqCst);
        // we're not saving `process_thread_context` because this will only be called from interrupt handler, and we don't want to save that
        // we want trampoline thread to always switch to user mode when switched to
        restore_kernel_thread(scheduler_thread_context);
        fence(Ordering::SeqCst);
    }

    pub(in super::super) unsafe fn switch_to_main(poll_result: ProcessPollResult) -> ! {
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
                panic!("process kernel thread cannot hold any locks across switches to main thread, found: {} locks", int_status.num_pauses);
            }
        });

        switch_to_scheduler_thread(poll_result);
        unreachable!();
    }

    pub(in super::super) unsafe fn switch_to_user_mode() -> ! {
        // interrupt handling will resume once we're in user mode
        interrupts_off();
        // while in user mode, use a different interrupt handler
        activate_user_process_interrupt_handler();
        // return to user mode with interrupts enabled
        s_csr::set_sstatus(s_csr::sstatus().set_spp(s_csr::SPP::User).set_spie(true));

        let process_ptr = get_current_process_ptr();

        let trapframe_ptr: *mut Trapframe = unsafe { (*process_ptr).trapframe_ptr() };
        let pc = unsafe { (*trapframe_ptr).pc };

        // set program counter
        s_csr::set_sepc(pc as u64);

        restore_user_registers_and_sret(&(*trapframe_ptr).regs as *const _);
    }
}
