use core::cell::Cell;
use core::num::NonZeroUsize;
use core::sync::atomic::{compiler_fence, AtomicBool, Ordering};

use crate::arch::get_hartid;
use crate::memory::VirtualAddress;
use crate::riscv::s_csr::{self, Exception as CPUException, STrap};
use crate::share::hart_local;
use crate::trap::{
    activate_kernel_interrupt_handler, bare_interrupts_off, bare_interrupts_on, interrupts_enabled,
    stop_hart_if_panicked, InterruptResult,
};

use super::context_switch::{self, CPURegisters, KernelThreadYieldContext, Trapframe};
use super::process::{ProcessPollResult, ProcessRunnable};
use super::syscall::{handle_syscall, SyscallOutcome};

// TODO: let threads finish + return values

hart_local! {
    static ref HART: Hart = Hart::new();
}

pub fn get_hart() -> &'static Hart {
    HART.get()
}

pub struct Hart {
    execution_state: HartExecutionState,
    // make hart struct non-send and non-sync
    _phantom: core::marker::PhantomData<*const ()>,
}
impl Hart {
    pub(super) const fn new() -> Self {
        Hart {
            execution_state: HartExecutionState::new(),
            _phantom: core::marker::PhantomData,
        }
    }

    pub unsafe fn handle_kernel_trap(
        &self,
        regs: *mut CPURegisters,
        sepc: u64,
        _sstatus: s_csr::Sstatus,
        scause: s_csr::Scause,
        handle_interrupt: fn(s_csr::Interrupt) -> InterruptResult,
    ) -> ! {
        let hartid = get_hartid();
        self.in_kernel_trap_handler_and_switch(|| {
            // TODO: print helpful info in case of kernel exceptions

            match scause.trap() {
                STrap::Interrupt(int) => match handle_interrupt(int) {
                    InterruptResult::Handled => {}
                    InterruptResult::Tick => {}
                },
                STrap::Exception(exc) => {
                    // TODO: handle exceptions in kernel and user code differently
                    panic!(
                        "kernel exception occurred: {:?}, pc: {:x}, hart: {}",
                        exc, sepc, hartid
                    );
                }
            }

            KernelTrapOutcome::ResumeKernel(regs)
        })
    }

    pub unsafe fn handle_exe_kernel_thread_trap(
        &self,
        regs: *mut CPURegisters,
        sepc: u64,
        _sstatus: s_csr::Sstatus,
        scause: s_csr::Scause,
        handle_interrupt: fn(s_csr::Interrupt) -> InterruptResult,
    ) -> ! {
        self.in_exe_kernel_trap_handler_and_switch(|kernel_thread_ptr| {
            let tf = (*kernel_thread_ptr).trapframe_ptr();
            (*tf).pc = sepc as usize;
            (*tf).regs = *regs;

            match scause.trap() {
                STrap::Interrupt(int) => match handle_interrupt(int) {
                    InterruptResult::Handled => {}
                    InterruptResult::Tick => {
                        return ExeKernelThreadTrapOutcome::YieldToScheduler;
                    }
                },
                STrap::Exception(exc) => {
                    // TODO: handle exceptions in kernel and user code differently
                    panic!(
                        "kernel thread exception occurred: {:?}, pc: {:x}",
                        exc, sepc
                    );
                }
            }

            ExeKernelThreadTrapOutcome::SwitchKernelThreadFirstTime
        });
    }

    pub unsafe fn handle_exe_user_trap(
        &self,
        regs: *mut CPURegisters,
        sepc: u64,
        _sstatus: s_csr::Sstatus,
        scause: s_csr::Scause,
        handle_interrupt: fn(s_csr::Interrupt) -> InterruptResult,
    ) -> ! {
        self.in_exe_user_trap_handler_and_switch(|proc| {
            let tf = (*proc).trapframe_ptr();
            (*tf).pc = sepc as usize;
            (*tf).regs = *regs;

            match scause.trap() {
                STrap::Interrupt(int) => match handle_interrupt(int) {
                    InterruptResult::Handled => {}
                    InterruptResult::Tick => {
                        // TODO: decide if we want to give up CPU now
                        return ExeUserTrapOutcome::YieldToScheduler;
                    }
                },
                STrap::Exception(exc) => match exc {
                    s_csr::Exception::UserEnvCall => {
                        // pc points at `ecall` instruction, but we want to return to the next instruction
                        (*tf).pc += 4;

                        // TODO: interrupts on?

                        match handle_syscall(proc) {
                            SyscallOutcome::Proceed => {}
                            SyscallOutcome::Exit(exit_code) => {
                                return ExeUserTrapOutcome::ExitProcess(exit_code);
                            }
                        }
                    }
                    _ => {
                        return ExeUserTrapOutcome::FaultProcess(exc);
                    }
                },
            }
            ExeUserTrapOutcome::SwitchToUser
        });
    }

    unsafe fn in_kernel_trap_handler_and_switch(
        &self,
        cb: impl FnOnce() -> KernelTrapOutcome,
    ) -> ! {
        let scheduler_trap_ctx = SchedulerTrapCtx::enter(&self);
        let outcome = cb();
        match outcome {
            KernelTrapOutcome::ResumeKernel(regs) => scheduler_trap_ctx.resume_kernel(regs),
        }
    }

    unsafe fn in_exe_kernel_trap_handler_and_switch(
        &self,
        cb: impl FnOnce(*mut KernelThreadRunnable) -> ExeKernelThreadTrapOutcome,
    ) -> ! {
        let kernel_thread_trap_ctx = KernelThreadTrapCtx::enter(&self);
        let outcome = cb(kernel_thread_trap_ctx.get_kernel_thread());
        match outcome {
            ExeKernelThreadTrapOutcome::YieldToScheduler => {
                kernel_thread_trap_ctx.switch_to_scheduler()
            }
            ExeKernelThreadTrapOutcome::SwitchKernelThreadFirstTime => {
                kernel_thread_trap_ctx.switch_to_kernel_thread()
            }
        }
    }

    unsafe fn in_exe_user_trap_handler_and_switch(
        &self,
        cb: impl FnOnce(*mut ProcessRunnable) -> ExeUserTrapOutcome,
    ) -> ! {
        let user_process_trap_ctx = UserProcessKernelThreadTrapCtx::enter(self);
        let outcome = cb(user_process_trap_ctx.get_process_ptr());
        match outcome {
            ExeUserTrapOutcome::YieldToScheduler => {
                user_process_trap_ctx.switch_to_scheduler(ProcessPollResult::Pending)
            }
            ExeUserTrapOutcome::ExitProcess(exit_code) => {
                // TODO: clean up process memory
                // return to scheduler — not using yield_to_scheduler because we do not want the process to change status to runnable
                user_process_trap_ctx.switch_to_scheduler(ProcessPollResult::Completed(exit_code));
                #[allow(unreachable_code)]
                {
                    unreachable!("zombie");
                }
            }
            ExeUserTrapOutcome::FaultProcess(exception) => {
                // TODO: clean up process memory
                // return to scheduler — not using yield_to_scheduler because we do not want the process to change status to runnable
                user_process_trap_ctx.switch_to_scheduler(ProcessPollResult::Failed(exception));
                #[allow(unreachable_code)]
                {
                    unreachable!("zombie");
                }
            }
            ExeUserTrapOutcome::SwitchToUser => user_process_trap_ctx.switch_to_user(),
        }
    }

    pub fn _construct_scheduler_ctx_(&'static self) -> SchedulerCtx {
        unsafe { SchedulerCtx::new(&self) }
    }
}

/// Run the passed closure by pausing interrupts before execution and unpausing after.
/// Calls to `without_interrupts` are ok to nest. See comment for `pause_interrupts`
pub fn without_interrupts<F, R>(f: F) -> R
where
    F: FnOnce() -> R,
{
    let pause_guard = pause_interrupts();
    let ret = f();
    drop(pause_guard);
    ret
}

/// Preempts interrupts until it's dropped.
/// Aware of whether it was created in an interrupt handler or not so that the matching unpause is not performed if the pause was not actually performed
/// (as is the case inside interrupt handlers - we don't want to accidentally enable interrupts while inside an interrupt handler)
pub struct InterruptPauseGuard {
    created_while_in_interrupt_handler: bool,
    _phantom: core::marker::PhantomData<*const ()>, // unimpl Send
}
// TODO: ideally should disallow automatic `Drop` so that unpause is always done manually
impl InterruptPauseGuard {
    fn new(hart: &Hart) -> Self {
        let created_while_in_interrupt_handler = hart.execution_state.is_in_interrupt_handler();
        InterruptPauseGuard {
            created_while_in_interrupt_handler,
            _phantom: core::marker::PhantomData,
        }
    }
}
impl Drop for InterruptPauseGuard {
    fn drop(&mut self) {
        if self.created_while_in_interrupt_handler {
            return;
        } else {
            _unpause_interrupts(get_hart());
        }
    }
}

/// If possible, prefer `without_interrupts`.
/// Like `interrupts_off`, except it's supposed to be matched with `unpause_interrupts`.
/// Interrupts are actually unpaused when number of pauses and unpauses are equal.
/// If interrupts were initially off, then they will stay off.
/// `InterruptPauseGuard` ensures that the matching unpause will be performed
#[must_use]
pub fn pause_interrupts() -> InterruptPauseGuard {
    let hart = get_hart();
    let guard = InterruptPauseGuard::new(hart);

    if guard.created_while_in_interrupt_handler {
        return guard;
    } else {
        _pause_interrupts(hart);
        return guard;
    }
}

fn _pause_interrupts(hart: &Hart) {
    let old = interrupts_enabled();

    bare_interrupts_off();

    let interrupts_status_cell = hart.execution_state.get_interrupts_status();
    let int_status = interrupts_status_cell.get();
    interrupts_status_cell.set(int_status.pause(old));
}

fn _unpause_interrupts(hart: &Hart) {
    if interrupts_enabled() {
        panic!("interrupts already enabled");
    }

    let interrupts_status_cell = hart.execution_state.get_interrupts_status();
    let int_status = interrupts_status_cell.get();
    let (next, should_reenable) = int_status.unpause();
    interrupts_status_cell.set(next);

    if should_reenable {
        bare_interrupts_on();
    }
}

#[derive(Debug, Copy, Clone)]
enum InterruptsStatus {
    Unpaused,
    Paused {
        depth: NonZeroUsize,
        prev_enabled: bool,
    },
}
impl InterruptsStatus {
    const fn empty() -> Self {
        InterruptsStatus::Unpaused
    }

    fn pause(&self, old: bool) -> Self {
        match self {
            InterruptsStatus::Unpaused => InterruptsStatus::Paused {
                depth: NonZeroUsize::new(1).unwrap(),
                prev_enabled: old,
            },
            InterruptsStatus::Paused {
                depth,
                prev_enabled,
            } => InterruptsStatus::Paused {
                depth: NonZeroUsize::new(depth.get() + 1).unwrap(),
                prev_enabled: *prev_enabled,
            },
        }
    }

    fn unpause(&self) -> (Self, bool) {
        match self {
            InterruptsStatus::Unpaused => panic!("already unpaused"),
            InterruptsStatus::Paused {
                depth,
                prev_enabled,
            } => {
                if depth.get() == 1 {
                    (InterruptsStatus::Unpaused, *prev_enabled)
                } else {
                    (
                        InterruptsStatus::Paused {
                            depth: NonZeroUsize::new(depth.get() - 1).unwrap(),
                            prev_enabled: *prev_enabled,
                        },
                        false,
                    )
                }
            }
        }
    }
}

enum KernelTrapOutcome {
    ResumeKernel(*mut context_switch::CPURegisters),
}

enum ExeKernelThreadTrapOutcome {
    YieldToScheduler,
    SwitchKernelThreadFirstTime,
}

enum ExeUserTrapOutcome {
    YieldToScheduler,
    ExitProcess(usize /* exit code */),
    FaultProcess(CPUException),
    SwitchToUser,
}

/// Kernel threads have their own context (callee-saved registers, sp, ra) + their own thread locals
/// Separate structs for scheduler thread, worker thread, & process trampoline thread
struct SchedulerThread {
    yield_context: KernelThreadYieldContext,
}
impl SchedulerThread {
    const fn new() -> Self {
        SchedulerThread {
            yield_context: KernelThreadYieldContext::empty(),
        }
    }
}

pub struct KernelThreadRunnable {
    // kernel threads are supposed to run forever, and never quit
    entry: fn() -> !,
    trapframe: Trapframe,
    trampoline_context: KernelThreadYieldContext,
}
impl KernelThreadRunnable {
    pub fn new(entry: fn() -> !, stack_start: VirtualAddress) -> Self {
        KernelThreadRunnable {
            entry,
            trapframe: Trapframe::with_pc_and_sp(
                (kernel_thread::thread_start as *const ()).expose_provenance(),
                // keep 128 bytes on the stack for trampoline
                // FIXME: can this be avoided?
                stack_start.as_usize() - 128,
            ),
            trampoline_context: KernelThreadYieldContext::with_ra_and_sp(
                kernel_thread_trap::kernel_thread_trampoline,
                stack_start,
            ),
        }
    }

    pub fn trapframe_ptr(&self) -> *mut Trapframe {
        &self.trapframe as *const _ as *mut _
    }
}
unsafe impl Sync for KernelThreadRunnable {}

pub struct ProcessTrampolineKernelThread {
    stack_start: VirtualAddress,
    yield_context: KernelThreadYieldContext,
}
impl ProcessTrampolineKernelThread {
    pub fn new(kernel_stack_start: VirtualAddress) -> Self {
        ProcessTrampolineKernelThread {
            stack_start: kernel_stack_start,
            yield_context: KernelThreadYieldContext::with_ra_and_sp(
                process_kernel_thread_trap::user_trampoline,
                kernel_stack_start,
            ),
        }
    }
}

/// Holds data that is meant to be shared between threads on the same hart, as a form of inter-thread communication
/// (e.g. between the scheduler thread and kernel thread in user process)
struct HartCell<T: Sync> {
    inner: Cell<T>,
}
impl<T: Sync> HartCell<T> {
    const fn new(initial: T) -> Self {
        HartCell {
            inner: Cell::new(initial),
        }
    }

    /// Returns previous value and replaces cell contents with `new_val`
    fn replace(&self, new_val: T) -> T {
        self.inner.replace(new_val)
    }

    /// Replaces cell contents and drops previous value
    fn set(&self, new_val: T) {
        self.inner.set(new_val);
    }
}
impl<T: Sync + Copy> HartCell<T> {
    /// Returns a copy
    fn get(&self) -> T {
        self.inner.get()
    }
}

/// Represents the current status of a hart, which includes:
/// 1) saved thread context of main (scheduler) kernel thread, which there is only one per hart
/// 2) the task (process) that is currently being executed, if any
struct HartExecutionState {
    current: HartCell<CurrentExecutionState>,
    // each hart has its own scheduler thread that is never moved to other harts
    scheduler_thread: SchedulerThread,
    is_in_interrupt_handler: AtomicBool,
    interrupt_status: Cell<InterruptsStatus>,
}
impl HartExecutionState {
    const fn new() -> Self {
        HartExecutionState {
            current: HartCell::new(CurrentExecutionState::Scheduler),
            scheduler_thread: SchedulerThread::new(),
            is_in_interrupt_handler: AtomicBool::new(false),
            interrupt_status: Cell::new(InterruptsStatus::empty()),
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

    fn put_process(&self, process_ptr: *mut ProcessRunnable) {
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

    fn current_process_ptr(&self) -> Option<*mut ProcessRunnable> {
        self.current.get().current_process_ptr()
    }

    fn is_running_process(&self) -> bool {
        self.current.get().current_process_ptr().is_some()
    }

    fn put_kernel_thread(&self, kernel_thread_ptr: *mut KernelThreadRunnable) {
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
            .current_kernel_thread_runnable()
            .expect("no current kernel thread");
        unsafe { &(&*kernel_thread_ptr).trampoline_context as *const _ as *mut _ }
    }

    #[inline]
    fn get_current_process_kernel_thread_context_ptr(&self) -> *const KernelThreadYieldContext {
        let process_ptr = self.current_process_ptr().expect("no current process");
        unsafe { &(&*process_ptr).kernel_trampoline_thread().yield_context as *const _ }
    }

    fn current_kernel_thread_runnable(&self) -> Option<*mut KernelThreadRunnable> {
        self.current.get().current_kernel_thread_ptr()
    }

    fn get_interrupts_status(&self) -> &Cell<InterruptsStatus> {
        &self.interrupt_status
    }

    #[inline]
    fn is_in_interrupt_handler(&self) -> bool {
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
    Running(*mut ProcessRunnable),
    /// a process is done running for the timeslice, and ProcessPollResult represents information about latest execution status of the process
    /// (such as whether it needs to be scheduled again, wait on something, has exited, etc)
    PollDone(ProcessPollResult),
}

#[derive(Clone, Copy, Debug)]
enum ExecutingThread {
    Running(*mut KernelThreadRunnable),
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
    fn current_process_ptr(&self) -> Option<*mut ProcessRunnable> {
        match self {
            CurrentExecutionState::Process(ExecutingProcess::Running(process_ptr)) => {
                Some(*process_ptr)
            }
            _ => None,
        }
    }

    fn current_kernel_thread_ptr(&self) -> Option<*mut KernelThreadRunnable> {
        match self {
            CurrentExecutionState::Kernel(ExecutingThread::Running(kernel_thread_ptr)) => {
                Some(*kernel_thread_ptr)
            }
            _ => None,
        }
    }
}
unsafe impl Sync for CurrentExecutionState {}

pub struct SchedulerCtx {
    hart: &'static Hart,
}

impl SchedulerCtx {
    pub(super) unsafe fn new(hart: &'static Hart) -> Self {
        SchedulerCtx { hart }
    }

    pub(super) fn run_worker(&mut self, kernel_thread: &mut KernelThreadRunnable) {
        unsafe {
            scheduler_thread::run_worker_thread_for_timeslice(self.hart, kernel_thread as *mut _)
        }
    }

    pub(super) fn run_process(&mut self, process: &mut ProcessRunnable) -> ProcessPollResult {
        unsafe { scheduler_thread::run_process_for_timeslice(self.hart, process as *mut _) }
    }
}

struct SchedulerTrapCtx<'a> {
    hart: &'a Hart,
}

impl<'a> SchedulerTrapCtx<'a> {
    unsafe fn enter(hart: &'a Hart) -> Self {
        hart.execution_state.mark_interrupt_handler_entry();
        // no need to activate kernel trap handler
        stop_hart_if_panicked();
        SchedulerTrapCtx { hart }
    }

    fn resume_kernel(self, regs: *mut CPURegisters) -> ! {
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

struct KernelThreadTrapCtx<'a> {
    hart: &'a Hart,
}

impl<'a> KernelThreadTrapCtx<'a> {
    unsafe fn enter(hart: &'a Hart) -> Self {
        hart.execution_state.mark_interrupt_handler_entry();
        activate_kernel_interrupt_handler();
        stop_hart_if_panicked();
        KernelThreadTrapCtx { hart }
    }

    fn get_kernel_thread(&self) -> *mut KernelThreadRunnable {
        self.hart
            .execution_state
            .current_kernel_thread_runnable()
            .expect("no current kernel thread")
    }

    fn switch_to_scheduler(self) -> ! {
        self.hart.execution_state.mark_interrupt_handler_exit();
        unsafe {
            kernel_thread_trap::switch_to_scheduler_thread(self.hart);
        }
    }

    fn switch_to_kernel_thread(self) -> ! {
        self.hart.execution_state.mark_interrupt_handler_exit();
        // FIXME: this could just be restore_kernel_registers_and_sret(&(*tf).regs as *const _);
        // but is that wanted? doesn't seem to work for user processes, might as well do the same for consistency
        unsafe {
            kernel_thread_trap::switch_to_kernel_thread_first_time(self.hart);
        }
    }
}

impl<'a> Drop for KernelThreadTrapCtx<'a> {
    fn drop(&mut self) {
        panic!("kernel thread trap state must be transitioned into another");
    }
}

struct UserProcessKernelThreadTrapCtx<'a> {
    hart: &'a Hart,
}

impl<'a> UserProcessKernelThreadTrapCtx<'a> {
    unsafe fn enter(hart: &'a Hart) -> Self {
        hart.execution_state.mark_interrupt_handler_entry();
        activate_kernel_interrupt_handler();
        stop_hart_if_panicked();
        UserProcessKernelThreadTrapCtx { hart }
    }

    fn get_process_ptr(&self) -> *mut ProcessRunnable {
        self.hart
            .execution_state
            .current_process_ptr()
            .expect("no current process")
    }

    fn switch_to_scheduler(self, poll_result: ProcessPollResult) -> ! {
        self.hart.execution_state.mark_interrupt_handler_exit();
        // TODO: clean up process memory on Completed or Failed
        // return to scheduler — not using yield_to_scheduler because we do not want the process to change status to runnable
        unsafe {
            process_kernel_thread_trap::switch_to_main(self.hart, poll_result);
        }
    }

    fn switch_to_user(self) -> ! {
        self.hart.execution_state.mark_interrupt_handler_exit();
        // FIXME: why can't this just be restore_kernel_registers_and_sret?
        unsafe {
            process_kernel_thread_trap::switch_to_user_mode(self.hart);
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
    use crate::trap::{bare_interrupts_off, bare_interrupts_on};

    use super::super::context_switch::yield_hart_to_kernel_thread;
    use super::super::Hart;
    use super::{InterruptsStatus, KernelThreadRunnable, ProcessPollResult, ProcessRunnable};

    pub(super) unsafe fn run_process_for_timeslice(
        hart: &Hart,
        process_ptr: *mut ProcessRunnable,
    ) -> ProcessPollResult {
        bare_interrupts_off();

        match hart.execution_state.get_interrupts_status().get() {
            InterruptsStatus::Unpaused => {}
            InterruptsStatus::Paused {
                depth,
                prev_enabled: _,
            } => {
                panic!(
                    "scheduler thread cannot hold locks across context switches, found: {} locks",
                    depth
                );
            }
        }

        let exec_state = &hart.execution_state;
        exec_state.put_process(process_ptr);
        // TODO: asid management
        vm::activate_process_page_table(unsafe { &*process_ptr }); // switch to process page table

        unsafe {
            let scheduler_thread_context =
                exec_state.get_scheduler_kernel_thread_yield_context_ptr();
            let process_thread_context = exec_state.get_current_process_kernel_thread_context_ptr();

            fence(Ordering::SeqCst);
            yield_hart_to_kernel_thread(scheduler_thread_context, process_thread_context);
            fence(Ordering::SeqCst);
        }

        let poll_result = exec_state.pop_process();
        vm::activate_kernel_page_table();

        bare_interrupts_on();

        poll_result
    }

    pub(super) unsafe fn run_worker_thread_for_timeslice(
        hart: &Hart,
        kernel_thread_ptr: *mut KernelThreadRunnable,
    ) {
        bare_interrupts_off();
        // TODO: is this needed in case of worker threads?
        match hart.execution_state.get_interrupts_status().get() {
            InterruptsStatus::Unpaused => {}
            InterruptsStatus::Paused {
                depth,
                prev_enabled: _,
            } => {
                panic!(
                    "scheduler thread cannot hold locks across context switches, found: {} locks",
                    depth
                );
            }
        }

        let hart_exec = &hart.execution_state; // FIXME
        hart_exec.put_kernel_thread(kernel_thread_ptr);

        let scheduler_thread_context = hart_exec.get_scheduler_kernel_thread_yield_context_ptr();
        let kernel_thread_context = hart_exec.get_current_kernel_thread_yield_context_ptr();

        fence(Ordering::SeqCst);
        yield_hart_to_kernel_thread(scheduler_thread_context, kernel_thread_context);
        fence(Ordering::SeqCst);

        hart_exec.pop_kernel_thread();
        bare_interrupts_on();
    }
}

mod kernel_thread {
    use super::get_hart;

    pub(super) extern "C" fn thread_start() -> ! {
        let thread_ptr = get_hart()
            .execution_state
            .current_kernel_thread_runnable()
            .expect("no current kernel thread");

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

mod kernel_thread_trap {
    use core::sync::atomic::{compiler_fence, Ordering};

    use crate::riscv::s_csr;
    use crate::trap::{activate_kernel_thread_interrupt_handler, bare_interrupts_off};

    use super::super::context_switch::{restore_kernel_registers_and_sret, restore_kernel_thread};
    use super::{get_hart, Hart};

    /// When main thread runs this process thread again, execution will resume after `switch_to_scheduler_thread` callsite
    pub(super) unsafe fn switch_to_scheduler_thread(hart: &Hart) -> ! {
        let exec_state = &hart.execution_state;
        let scheduler_thread_context = exec_state.get_scheduler_kernel_thread_yield_context_ptr();

        // no need to exec_state.pop_kernel_thread() — already in kernel thread

        compiler_fence(Ordering::SeqCst);
        restore_kernel_thread(scheduler_thread_context);
        #[allow(unreachable_code)]
        {
            compiler_fence(Ordering::SeqCst);
            unreachable!();
        }
    }

    pub(super) unsafe fn kernel_thread_trampoline() -> ! {
        let hart = get_hart();
        switch_to_kernel_thread_first_time(hart);
    }

    pub(super) unsafe fn switch_to_kernel_thread_first_time(hart: &Hart) -> ! {
        bare_interrupts_off();

        activate_kernel_thread_interrupt_handler();

        // return to supervisor mode with interrupts enabled
        s_csr::set_sstatus(
            s_csr::sstatus()
                .set_spp(s_csr::SPP::Supervisor)
                .set_spie(true),
        );

        let thread_ptr = hart
            .execution_state
            .current_kernel_thread_runnable()
            .expect("no current kernel thread");

        let pc = unsafe { (*thread_ptr).trapframe.pc };
        // set program counter to kernel thread entry
        s_csr::set_sepc(pc as u64);

        restore_kernel_registers_and_sret(&(*thread_ptr).trapframe.regs);
    }
}

/// Utilities that only make sense when we're in process kernel thread
mod process_kernel_thread_trap {
    use core::sync::atomic::{compiler_fence, Ordering};

    use crate::riscv::s_csr;
    use crate::trap::{
        activate_user_process_interrupt_handler, bare_interrupts_off, interrupts_enabled,
    };

    use super::super::context_switch::{
        restore_kernel_thread, restore_user_registers_and_sret, Trapframe,
    };
    use super::{get_hart, Hart, InterruptsStatus, ProcessPollResult};

    /// When main thread runs this process thread again, execution will resume after `switch_to_main` callsite
    pub(super) unsafe fn switch_to_main(hart: &Hart, poll_result: ProcessPollResult) -> ! {
        if interrupts_enabled() {
            panic!("switch to main interruptable");
        }

        // FIXME: RUST WEIRD: weirdly, this does not seem to work properly, try this:
        // println!(
        //     "i {:?}, {:?}",
        //     int_status.num_pauses,
        //     int_status.num_pauses != 0
        // );
        // prints "1, true" and yet the conditional branch does not run
        match hart.execution_state.get_interrupts_status().get() {
            InterruptsStatus::Unpaused => {}
            InterruptsStatus::Paused {
                depth,
                prev_enabled: _,
            } => {
                panic!("process kernel thread cannot hold any locks across switches to main thread, found: {} locks", depth);
            }
        }

        let exec_state = &hart.execution_state;
        let scheduler_thread_context = exec_state.get_scheduler_kernel_thread_yield_context_ptr();

        exec_state.set_poll_result(poll_result);

        compiler_fence(Ordering::SeqCst);
        // we're not saving `process_thread_context` because this will only be called from interrupt handler, and we don't want to save that
        // we want trampoline thread to always switch to user mode when switched to
        restore_kernel_thread(scheduler_thread_context);
        #[allow(unreachable_code)]
        {
            compiler_fence(Ordering::SeqCst);
            unreachable!();
        }
    }

    pub(super) unsafe fn user_trampoline() -> ! {
        let hart = get_hart();
        switch_to_user_mode(hart);
    }

    pub(super) unsafe fn switch_to_user_mode(hart: &Hart) -> ! {
        // interrupt handling will resume once we're in user mode
        bare_interrupts_off();
        // while in user mode, use a different interrupt handler
        activate_user_process_interrupt_handler();
        // return to user mode with interrupts enabled
        s_csr::set_sstatus(s_csr::sstatus().set_spp(s_csr::SPP::User).set_spie(true));

        let process_ptr = hart
            .execution_state
            .current_process_ptr()
            .expect("no current process");

        let trapframe_ptr: *mut Trapframe = unsafe { (*process_ptr).trapframe_ptr() };
        let pc = unsafe { (*trapframe_ptr).pc };

        // set program counter
        s_csr::set_sepc(pc as u64);

        restore_user_registers_and_sret(&(*trapframe_ptr).regs as *const _);
    }
}
