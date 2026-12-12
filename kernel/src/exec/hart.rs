use core::cell::{Cell, UnsafeCell};
use core::num::NonZeroUsize;
use core::sync::atomic::{AtomicBool, Ordering, compiler_fence};

use crate::arch::get_hartid;
use crate::irq::{TrapCause, uniformly_handle_device_and_clock_interrupts};
use crate::memory::VirtualAddress;
use crate::share::hart_local;
use crate::trap::{
    RawTrapInfo, activate_kernel_interrupt_handler, bare_interrupts_off, bare_interrupts_on,
    interrupts_enabled, stop_hart_if_panicked,
};

use super::context_switch::{self, CPURegisters, KernelThreadYieldContext, Trapframe};
use super::process::{ProcessPollResult, ProcessRunnable};

// TODO: let threads finish + return values

hart_local! {
    static ref HART: Hart = Hart::new();
}

fn get_hart<'a>(guard: &'a InterruptPauseGuard) -> &'a Hart {
    HART.get(guard)
}

pub unsafe fn get_hart_unchecked() -> &'static Hart {
    unsafe { HART.get_unchecked() }
}

#[repr(align(64))]
pub struct Hart {
    execution_state: HartExecutionState,
}
impl Hart {
    pub(super) const fn new() -> Self {
        Hart {
            execution_state: HartExecutionState::new(),
        }
    }

    pub unsafe fn handle_kernel_trap(&self, raw_trap_info: RawTrapInfo) -> ! {
        let hartid = get_hartid();
        stop_hart_if_panicked();
        // kernel interrupt handler already active
        let scheduler_trap_ctx = unsafe { SchedulerTrapCtx::enter(&self) };
        let trap_info = uniformly_handle_device_and_clock_interrupts(raw_trap_info);

        match trap_info.cause {
            TrapCause::HandledDeviceInterrupt => {}
            TrapCause::HandledTickInterrupt => {}
            TrapCause::Exception(exc) => {
                // TODO: handle exceptions in kernel and user code differently
                panic!(
                    "kernel exception occurred: {:?}, pc: {:x}, stval: {:x}, hart: {}",
                    exc, trap_info.sepc, trap_info.stval, hartid
                );
            }
        }

        scheduler_trap_ctx.resume_kernel(trap_info.regs)
    }

    pub unsafe fn handle_exe_kernel_thread_trap(&self, raw_trap_info: RawTrapInfo) -> ! {
        stop_hart_if_panicked();
        activate_kernel_interrupt_handler();

        let kernel_thread_trap_ctx = unsafe { KernelThreadTrapCtx::enter(&self) };
        let trap_info = uniformly_handle_device_and_clock_interrupts(raw_trap_info);
        let kernel_thread_ptr = kernel_thread_trap_ctx.get_kernel_thread();

        unsafe {
            let tf = (*kernel_thread_ptr).trapframe_ptr();
            (*tf).pc = trap_info.sepc as usize;
            (*tf).regs = *trap_info.regs;
        }

        kernel_thread_trap_ctx.switch_to_scheduler(GuestTrapInfo {
            cause: trap_info.cause,
            stval: trap_info.stval,
        });
    }

    pub unsafe fn handle_exe_user_trap(&self, raw_trap_info: RawTrapInfo) -> ! {
        stop_hart_if_panicked();
        activate_kernel_interrupt_handler();

        let user_process_trap_ctx = unsafe { UserProcessKernelThreadTrapCtx::enter(self) };
        let trap_info = uniformly_handle_device_and_clock_interrupts(raw_trap_info);
        let proc = user_process_trap_ctx.get_process_ptr();

        unsafe {
            let tf = (*proc).trapframe_ptr();
            (*tf).pc = trap_info.sepc as usize;
            (*tf).regs = *trap_info.regs;
        }

        user_process_trap_ctx.switch_to_scheduler(GuestTrapInfo {
            cause: trap_info.cause,
            stval: trap_info.stval,
        });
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

/// If possible, prefer `without_interrupts`.
/// Like `interrupts_off`, except it's supposed to be matched with `unpause_interrupts`.
/// Interrupts are actually unpaused when number of pauses and unpauses are equal.
/// If interrupts were initially off, then they will stay off.
/// `InterruptPauseGuard` ensures that the matching unpause will be performed
#[must_use]
pub fn pause_interrupts() -> InterruptPauseGuard {
    InterruptPauseGuard::new()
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
    fn new() -> Self {
        let old_interrupts = bare_interrupts_off();

        let hart = unsafe { get_hart_unchecked() };
        let created_while_in_interrupt_handler = hart.execution_state.is_in_interrupt_handler();
        let guard = InterruptPauseGuard {
            created_while_in_interrupt_handler,
            _phantom: core::marker::PhantomData,
        };

        if guard.created_while_in_interrupt_handler {
            return guard;
        } else {
            let interrupts_status_cell = hart.execution_state.get_interrupts_status();
            let int_status = interrupts_status_cell.get();
            interrupts_status_cell.set(int_status.pause(old_interrupts));
            return guard;
        }
    }
}
impl Drop for InterruptPauseGuard {
    fn drop(&mut self) {
        if self.created_while_in_interrupt_handler {
            return;
        } else {
            unsafe {
                let hart = get_hart_unchecked();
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
        }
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

#[derive(Clone, Copy, Debug)]
struct GuestTrapInfo {
    cause: TrapCause,
    stval: u64,
}

/// Kernel threads have their own context (callee-saved registers, sp, ra) + their own thread locals
/// Separate structs for scheduler thread, worker thread, & process trampoline thread
struct SchedulerThread {
    yield_context: UnsafeCell<KernelThreadYieldContext>,
}
impl SchedulerThread {
    const fn new() -> Self {
        SchedulerThread {
            yield_context: UnsafeCell::new(KernelThreadYieldContext::empty()),
        }
    }
}

pub struct KernelThreadRunnable {
    // kernel threads are supposed to run forever, and never quit
    entry: fn() -> !,
    trapframe: UnsafeCell<Trapframe>,
    trampoline_context: UnsafeCell<KernelThreadYieldContext>,
}
impl KernelThreadRunnable {
    pub fn new(entry: fn() -> !, stack_start: VirtualAddress) -> Self {
        KernelThreadRunnable {
            entry,
            trapframe: UnsafeCell::new(Trapframe::with_pc_and_sp(
                (kernel_thread::thread_start as *const ()).expose_provenance(),
                // keep 1024 bytes on the stack for trampoline
                // FIXME: can this be avoided?
                stack_start.as_usize() - 1024,
            )),
            trampoline_context: UnsafeCell::new(KernelThreadYieldContext::with_ra_and_sp(
                kernel_thread_trap::kernel_thread_trampoline,
                stack_start,
            )),
        }
    }

    pub fn trapframe_ptr(&self) -> *mut Trapframe {
        self.trapframe.get()
    }
}

pub struct ProcessTrampolineKernelThread {
    stack_start: VirtualAddress,
    yield_context: UnsafeCell<KernelThreadYieldContext>,
}
impl ProcessTrampolineKernelThread {
    pub fn new(kernel_stack_start: VirtualAddress) -> Self {
        ProcessTrampolineKernelThread {
            stack_start: kernel_stack_start,
            yield_context: UnsafeCell::new(KernelThreadYieldContext::with_ra_and_sp(
                process_kernel_thread_trap::user_trampoline,
                kernel_stack_start,
            )),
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
    fn update(&self, f: impl FnOnce(T) -> T) {
        self.inner.update(f);
    }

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

    fn pop_process(&self) -> GuestTrapInfo {
        let prev = self.current.replace(CurrentExecutionState::Scheduler);
        match prev {
            CurrentExecutionState::Process(ExecutingProcess::Trapped(trap_info)) => trap_info,
            _ => panic!("No current yielded process, found: {:?}", prev),
        }
    }

    fn put_process(&self, process_ptr: *mut ProcessRunnable) {
        self.current
            .set(CurrentExecutionState::Process(ExecutingProcess::Running(
                process_ptr,
            )));
    }

    fn set_process_trap(&self, trap_info: GuestTrapInfo) {
        self.current.update(|curr| match curr {
            CurrentExecutionState::Process(ExecutingProcess::Running(_)) => {
                CurrentExecutionState::Process(ExecutingProcess::Trapped(trap_info))
            }
            _ => panic!("cannot set process trap info, no current running process"),
        });
    }

    fn current_process_ptr(&self) -> Option<*mut ProcessRunnable> {
        self.current.get().current_process_ptr()
    }

    fn put_kernel_thread(&self, kernel_thread_ptr: *mut KernelThreadRunnable) {
        self.current
            .set(CurrentExecutionState::Kernel(ExecutingThread::Running(
                kernel_thread_ptr,
            )));
    }

    fn set_kernel_thread_trap(&self, trap_info: GuestTrapInfo) {
        self.current.update(|curr| match curr {
            CurrentExecutionState::Kernel(ExecutingThread::Running(_)) => {
                CurrentExecutionState::Kernel(ExecutingThread::Trapped(trap_info))
            }
            _ => panic!("cannot set kernel thread trap info, no current running kernel thread"),
        });
    }

    fn pop_kernel_thread(&self) -> GuestTrapInfo {
        let prev = self.current.replace(CurrentExecutionState::Scheduler);
        match prev {
            CurrentExecutionState::Kernel(ExecutingThread::Trapped(trap_info)) => trap_info,
            _ => panic!("No current yielded kernel thread, found: {:?}", prev),
        }
    }

    #[inline]
    fn get_scheduler_kernel_thread_yield_context_ptr(&self) -> *mut KernelThreadYieldContext {
        self.scheduler_thread.yield_context.get()
    }

    #[inline]
    fn get_current_kernel_thread_yield_context_ptr(&self) -> *const KernelThreadYieldContext {
        let kernel_thread_ptr = self
            .current_kernel_thread_runnable()
            .expect("no current kernel thread");
        unsafe { (&*kernel_thread_ptr).trampoline_context.get() }
    }

    #[inline]
    fn get_current_process_kernel_thread_context_ptr(&self) -> *const KernelThreadYieldContext {
        let process_ptr = self.current_process_ptr().expect("no current process");
        unsafe {
            (&*process_ptr)
                .kernel_trampoline_thread()
                .yield_context
                .get()
        }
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
unsafe impl Send for HartExecutionState {}

#[derive(Clone, Copy, Debug)]
enum ExecutingProcess {
    /// a process is currently running on the hart
    // TODO: replace pointer to process with ref, maybe?
    Running(*mut ProcessRunnable),
    /// a process was interrupted by a trap
    Trapped(GuestTrapInfo),
}

#[derive(Clone, Copy, Debug)]
enum ExecutingThread {
    Running(*mut KernelThreadRunnable),
    Trapped(GuestTrapInfo),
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
        KernelThreadTrapCtx { hart }
    }

    fn get_kernel_thread(&self) -> *mut KernelThreadRunnable {
        self.hart
            .execution_state
            .current_kernel_thread_runnable()
            .expect("no current kernel thread")
    }

    fn switch_to_scheduler(self, trap_info: GuestTrapInfo) -> ! {
        self.hart.execution_state.mark_interrupt_handler_exit();
        unsafe {
            kernel_thread_trap::switch_to_scheduler_thread(self.hart, trap_info);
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
        UserProcessKernelThreadTrapCtx { hart }
    }

    fn get_process_ptr(&self) -> *mut ProcessRunnable {
        self.hart
            .execution_state
            .current_process_ptr()
            .expect("no current process")
    }

    fn switch_to_scheduler(self, trap_info: GuestTrapInfo) -> ! {
        self.hart.execution_state.mark_interrupt_handler_exit();
        // TODO: clean up process memory on Completed or Failed
        // return to scheduler — not using yield_to_scheduler because we do not want the process to change status to runnable
        unsafe {
            process_kernel_thread_trap::switch_to_main(self.hart, trap_info);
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
    use core::sync::atomic::{Ordering, compiler_fence};

    use crate::exec::syscall::{SyscallOutcome, handle_syscall};
    use crate::irq::TrapCause;
    use crate::memory::vm;
    use crate::riscv::s_csr;
    use crate::trap::{bare_interrupts_off, bare_interrupts_on};

    use super::super::Hart;
    use super::super::context_switch::yield_hart_to_kernel_thread;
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
        // TODO: asid management
        unsafe {
            vm::activate_process_page_table(&*process_ptr); // switch to process page table
        }

        let poll_result = loop {
            exec_state.put_process(process_ptr);
            let scheduler_thread_context =
                exec_state.get_scheduler_kernel_thread_yield_context_ptr();
            let process_thread_context = exec_state.get_current_process_kernel_thread_context_ptr();

            compiler_fence(Ordering::SeqCst);
            unsafe {
                yield_hart_to_kernel_thread(scheduler_thread_context, process_thread_context);
            }
            compiler_fence(Ordering::SeqCst);

            let trap_info = exec_state.pop_process();

            match trap_info.cause {
                TrapCause::HandledDeviceInterrupt => continue,
                TrapCause::HandledTickInterrupt => {
                    // TODO: decide if we want to give up CPU now
                    break ProcessPollResult::Pending;
                }
                TrapCause::Exception(exc) => match exc {
                    s_csr::Exception::UserEnvCall => {
                        unsafe {
                            let tf = (*process_ptr).trapframe_ptr();

                            // pc points at `ecall` instruction, but we want to return to the next instruction
                            (*tf).pc += 4;

                            // TODO: interrupts on?

                            match handle_syscall(process_ptr) {
                                SyscallOutcome::Proceed => {}
                                SyscallOutcome::Exit(exit_code) => {
                                    break ProcessPollResult::Completed(exit_code);
                                }
                            }
                        }
                    }
                    _ => {
                        break ProcessPollResult::Failed(exc);
                    }
                },
            }
        };

        vm::activate_kernel_page_table();

        unsafe {
            bare_interrupts_on();
        }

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

        loop {
            hart_exec.put_kernel_thread(kernel_thread_ptr);
            let scheduler_thread_context =
                hart_exec.get_scheduler_kernel_thread_yield_context_ptr();
            let kernel_thread_context = hart_exec.get_current_kernel_thread_yield_context_ptr();

            compiler_fence(Ordering::SeqCst);
            unsafe {
                yield_hart_to_kernel_thread(scheduler_thread_context, kernel_thread_context);
            }
            compiler_fence(Ordering::SeqCst);

            let trap_info = hart_exec.pop_kernel_thread();
            let sepc = unsafe { (*(*kernel_thread_ptr).trapframe_ptr()).pc };

            match trap_info.cause {
                TrapCause::HandledDeviceInterrupt => continue,
                TrapCause::HandledTickInterrupt => break,
                TrapCause::Exception(exc) => {
                    // TODO: handle exceptions in kernel and user code differently
                    panic!(
                        "kernel thread exception occurred: {:?}, pc: {:x}, stval: {:x}",
                        exc, sepc, trap_info.stval
                    );
                }
            }
        }

        unsafe {
            bare_interrupts_on();
        }
    }
}

mod kernel_thread {
    use crate::exec::pause_interrupts;

    use super::get_hart;

    pub(super) extern "C" fn thread_start() -> ! {
        let entry_fn = {
            let guard = pause_interrupts();
            let thread_ptr = get_hart(&guard)
                .execution_state
                .current_kernel_thread_runnable()
                .expect("no current kernel thread");

            unsafe { (*thread_ptr).entry }
        };
        entry_fn();
        #[allow(unreachable_code)]
        {
            panic!("kernel threads are not supposed to finish");
        }
        // TODO: allow threads to finish instead of running forever
    }
}

mod kernel_thread_trap {
    use core::sync::atomic::{Ordering, compiler_fence};

    use crate::riscv::s_csr;
    use crate::trap::{
        activate_kernel_thread_interrupt_handler, bare_interrupts_off, interrupts_enabled,
    };

    use super::super::context_switch::{restore_kernel_registers_and_sret, restore_kernel_thread};
    use super::{GuestTrapInfo, Hart, get_hart_unchecked};

    /// When main thread runs this process thread again, execution will resume after `switch_to_scheduler_thread` callsite
    pub(super) unsafe fn switch_to_scheduler_thread(hart: &Hart, trap_info: GuestTrapInfo) -> ! {
        if interrupts_enabled() {
            panic!("switch to scheduler interruptable");
        }

        let exec_state = &hart.execution_state;
        let scheduler_thread_context = exec_state.get_scheduler_kernel_thread_yield_context_ptr();

        exec_state.set_kernel_thread_trap(trap_info);

        compiler_fence(Ordering::SeqCst);
        unsafe {
            restore_kernel_thread(scheduler_thread_context);
        }
        #[allow(unreachable_code)]
        {
            compiler_fence(Ordering::SeqCst);
            unreachable!();
        }
    }

    pub(super) unsafe fn kernel_thread_trampoline() -> ! {
        unsafe {
            let hart = get_hart_unchecked();
            switch_to_kernel_thread(hart);
        }
    }

    pub(super) unsafe fn switch_to_kernel_thread(hart: &Hart) -> ! {
        bare_interrupts_off();

        unsafe {
            activate_kernel_thread_interrupt_handler();

            // return to supervisor mode with interrupts enabled
            s_csr::set_sstatus(
                s_csr::sstatus()
                    .set_spp(s_csr::SPP::Supervisor)
                    .set_spie(true),
            );
        }

        let thread_ptr = hart
            .execution_state
            .current_kernel_thread_runnable()
            .expect("no current kernel thread");

        let trapframe_ptr = unsafe { (*thread_ptr).trapframe_ptr() };

        let pc = unsafe { (*trapframe_ptr).pc };
        // set program counter to kernel thread entry
        s_csr::set_sepc(pc as u64);

        unsafe {
            restore_kernel_registers_and_sret(&(*trapframe_ptr).regs);
        }
    }
}

/// Utilities that only make sense when we're in process kernel thread
mod process_kernel_thread_trap {
    use core::sync::atomic::{Ordering, compiler_fence};

    use crate::riscv::s_csr;
    use crate::trap::{
        activate_user_process_interrupt_handler, bare_interrupts_off, interrupts_enabled,
    };

    use super::super::context_switch::{restore_kernel_thread, restore_user_registers_and_sret};
    use super::{GuestTrapInfo, Hart, InterruptsStatus, get_hart_unchecked};

    /// When main thread runs this process thread again, execution will resume after `switch_to_main` callsite
    pub(super) unsafe fn switch_to_main(hart: &Hart, trap_info: GuestTrapInfo) -> ! {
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
                panic!(
                    "process kernel thread cannot hold any locks across switches to main thread, found: {} locks",
                    depth
                );
            }
        }

        let exec_state = &hart.execution_state;
        let scheduler_thread_context = exec_state.get_scheduler_kernel_thread_yield_context_ptr();

        exec_state.set_process_trap(trap_info);

        compiler_fence(Ordering::SeqCst);
        // we're not saving `process_thread_context` because this will only be called from interrupt handler, and we don't want to save that
        // we want trampoline thread to always switch to user mode when switched to
        unsafe {
            restore_kernel_thread(scheduler_thread_context);
        }
        #[allow(unreachable_code)]
        {
            compiler_fence(Ordering::SeqCst);
            unreachable!();
        }
    }

    pub(super) unsafe fn user_trampoline() -> ! {
        unsafe {
            let hart = get_hart_unchecked();
            switch_to_user_mode(hart);
        }
    }

    pub(super) unsafe fn switch_to_user_mode(hart: &Hart) -> ! {
        // interrupt handling will resume once we're in user mode
        bare_interrupts_off();
        unsafe {
            // while in user mode, use a different interrupt handler
            activate_user_process_interrupt_handler();
            // return to user mode with interrupts enabled
            s_csr::set_sstatus(s_csr::sstatus().set_spp(s_csr::SPP::User).set_spie(true));
        }

        let process_ptr = hart
            .execution_state
            .current_process_ptr()
            .expect("no current process");

        let trapframe_ptr = unsafe { (*process_ptr).trapframe_ptr() };
        let pc = unsafe { (*trapframe_ptr).pc };

        // set program counter
        s_csr::set_sepc(pc as u64);

        unsafe {
            restore_user_registers_and_sret(&(*trapframe_ptr).regs as *const _);
        }
    }
}
