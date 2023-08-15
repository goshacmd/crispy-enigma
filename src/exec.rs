use core::cell::UnsafeCell;
use core::mem;

use crate::context_switch::ThreadContext;
use crate::kernel::get_hartid;
use crate::memory::VirtualAddress;
use crate::platform::QemuVirtMachine::HARTS;
use crate::process::{Process, ProcessPollResult};
use crate::riscv::s_csr::Exception as CPUException;
use crate::trap::ThreadInterruptsStatus;

/// Kernel threads have their own context (callee-saved registers, sp, ra) + their own thread locals
pub struct KernelThread {
    context: ThreadContext,
    interrupts_status: ThreadLocal<ThreadInterruptsStatus>,
}
impl KernelThread {
    pub const fn main_hart_thread() -> Self {
        KernelThread {
            context: ThreadContext::empty(),
            interrupts_status: ThreadLocal::new(ThreadInterruptsStatus::empty()),
        }
    }

    pub fn process_kernel_thread(kernel_stack_start: VirtualAddress) -> Self {
        KernelThread {
            context: ThreadContext::with_ra_and_sp(
                process_kernel_thread::switch_to_user_mode,
                kernel_stack_start,
            ),
            interrupts_status: ThreadLocal::new(ThreadInterruptsStatus::empty()),
        }
    }
}

/// Holds data that is meant to be shared between threads on the same hart, as a form of inter-thread communication
/// (e.g. between the scheduler thread and kernel thread in user process)
struct InterThreadCell<T> {
    inner: UnsafeCell<T>,
}
impl<T> InterThreadCell<T> {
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
impl<T: Copy> InterThreadCell<T> {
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
    current_process: InterThreadCell<CurrentProcessState>,
    main_thread: KernelThread,
}
impl HartExecutionState {
    const fn new() -> Self {
        HartExecutionState {
            current_process: InterThreadCell::new(CurrentProcessState::None),
            main_thread: KernelThread::main_hart_thread(),
        }
    }

    #[inline]
    fn get_main_thread_context_ptr(&self) -> *mut ThreadContext {
        &self.main_thread.context as *const _ as *mut _
    }

    #[inline]
    fn get_current_process_thread_context_ptr(&self) -> *mut ThreadContext {
        unsafe {
            &(&*self.current_process.get().unwrap_current_process_ptr())
                .kernel_thread()
                .context as *const _ as *mut _
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum CurrentProcessState {
    /// no process is currently running on the hart - which means the main thread is currently active
    None,
    /// a process is currently running on the hart (either in user mode or its kernel thread)
    // TODO: replace pointer to process with ref, maybe?
    Running(*mut Process),
    /// a process is done running for the timeslice, and ProcessPollResult represents information about latest execution status of the process
    /// (such as whether it needs to be scheduled again, wait on something, has exited, etc)
    Done(ProcessPollResult),
}
impl CurrentProcessState {
    /// Will panick if no current process
    fn unwrap_current_process_ptr(&self) -> *mut Process {
        match self {
            CurrentProcessState::Running(process_ptr) => *process_ptr,
            _ => panic!("No current process, found {:?}", self),
        }
    }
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

/// Utilities that make sense on any kernel thread
pub mod current_thread {
    use super::{
        get_current_hart_exec_state, CurrentProcessState, ThreadInterruptsStatus, ThreadLocal,
    };

    // 'static within current thread's execution context, since it exists as long as the thread dose
    pub fn get_current_thread_interrupts_status() -> &'static ThreadLocal<ThreadInterruptsStatus> {
        let exec_state = get_current_hart_exec_state();
        match exec_state.current_process.get() {
            CurrentProcessState::Running(process_ptr) => {
                &unsafe { &*process_ptr }.kernel_thread().interrupts_status
            }
            _ => &exec_state.main_thread.interrupts_status,
        }
    }

    pub fn is_running_process() -> bool {
        let exec_state = get_current_hart_exec_state();
        match exec_state.current_process.get() {
            CurrentProcessState::Running(_) => true,
            _ => false,
        }
    }
}

/// Utilities that only make sense when we're on the main kernel thread
pub mod main_kernel_thread {
    use core::sync::atomic::{fence, Ordering};

    use crate::context_switch::switch_hart_thread_context;
    use crate::memory::vm;
    use crate::trap::interrupts_off;

    use super::{
        current_thread, get_current_hart_exec_state, CurrentProcessState, Process,
        ProcessPollResult,
    };

    fn set_current_process(process_ptr: *mut Process) {
        let exec_state = get_current_hart_exec_state();
        exec_state
            .current_process
            .set(CurrentProcessState::Running(process_ptr));
    }

    /// Resets current hart status and returns poll result.
    /// Will panic if there was no current process that has set its poll result previously
    fn pop_current_process() -> ProcessPollResult {
        let exec_state = get_current_hart_exec_state();
        let prev = exec_state
            .current_process
            .replace(CurrentProcessState::None);
        match prev {
            CurrentProcessState::Done(poll_result) => poll_result,
            _ => panic!("No current yielded process"),
        }
    }

    /// Will return once process kernel thread yields
    unsafe fn switch_to_process_kernel_thread() {
        let exec_state = get_current_hart_exec_state();
        let main_thread_context = exec_state.get_main_thread_context_ptr();
        let process_thread_context = exec_state.get_current_process_thread_context_ptr();

        fence(Ordering::SeqCst);
        switch_hart_thread_context(main_thread_context, process_thread_context);
        fence(Ordering::SeqCst);
    }

    pub fn run_process_for_timeslice(process_ptr: *mut Process) -> ProcessPollResult {
        interrupts_off();

        current_thread::get_current_thread_interrupts_status().with(|int_status| {
            if int_status.num_pauses > 1 {
                println!("scheduler thread cannot hold more than one lock (for process itself) across context switches, found: {} locks", int_status.num_pauses);
                loop {}
            }
        });

        set_current_process(process_ptr);
        vm::activate_process_page_table(unsafe { &*process_ptr }); // switch to process page table

        unsafe { switch_to_process_kernel_thread() };

        let poll_result = pop_current_process();
        vm::activate_kernel_page_table();

        poll_result
    }
}

/// Utilities that only make sense when we're in process kernel thread
pub mod process_kernel_thread {
    use core::arch::asm;
    use core::sync::atomic::{fence, Ordering};

    use crate::context_switch::{
        supervisor_to_user_switch_and_sret, switch_hart_thread_context, Trapframe,
    };
    use crate::kernel::get_hartid;
    use crate::memory::VirtualAddress;
    use crate::riscv::s_csr;
    use crate::trap::{
        activate_user_process_interrupt_handler, interrupts_enabled, interrupts_off,
    };

    use super::{
        current_thread, get_current_hart_exec_state, CurrentProcessState, Process,
        ProcessPollResult,
    };

    fn set_poll_result(poll_result: ProcessPollResult) {
        let exec_state = get_current_hart_exec_state();
        exec_state
            .current_process
            .set(CurrentProcessState::Done(poll_result))
    }

    pub fn get_current_process_ptr() -> *mut Process {
        let exec_state = get_current_hart_exec_state();
        exec_state
            .current_process
            .get()
            .unwrap_current_process_ptr()
    }

    /// When main thread runs this process thread again, execution will resume after `switch_to_main_kernel_thread` callsite
    unsafe fn switch_to_main_kernel_thread(poll_result: ProcessPollResult) {
        let exec_state = get_current_hart_exec_state();
        let main_thread_context = exec_state.get_main_thread_context_ptr();
        let process_thread_context = exec_state.get_current_process_thread_context_ptr();

        set_poll_result(poll_result);

        fence(Ordering::SeqCst);
        switch_hart_thread_context(process_thread_context, main_thread_context);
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

        unsafe { switch_to_main_kernel_thread(poll_result) };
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
            (*trapframe).kernel_hartid = get_hartid() as usize;
            (*trapframe).kernel_sp = kernel_sp._as_usize();
        }

        unsafe {
            asm!(supervisor_to_user_switch_and_sret!());
        }

        loop {}
    }
}

// one per hart
static mut HART_EXECUTION_STATES: [HartExecutionState; HARTS] = [
    HartExecutionState::new(),
    HartExecutionState::new(),
    HartExecutionState::new(),
    HartExecutionState::new(),
];
// `HART_EXECUTION_STATES` is not meant to be used directly, but via this getter fn
#[inline]
fn get_current_hart_exec_state() -> &'static HartExecutionState {
    unsafe { &mut HART_EXECUTION_STATES[get_hartid() as usize] }
}
