use crate::program_loader;
use crate::riscv::s_csr::Exception as CPUException;
use crate::share::{hart_local, Global};
use crate::trap::ThreadInterruptsStatus;

pub mod context_switch;
mod hart_exec_state;
mod process;
mod scheduler;
pub mod syscall;
mod worker;

use hart_exec_state::{
    current_thread, kernel_thread, process_kernel_thread, scheduler_thread, HartExecutionState,
};
use process::{create_process, ProcessPollResult};
use scheduler::RoundRobinScheduler;

pub use process::{Process, ProcessId};

static SCHEDULER: Global<RoundRobinScheduler> =
    Global::new("scheduler already initialized", "scheduler not initialized");
fn get_scheduler() -> &'static RoundRobinScheduler {
    SCHEDULER.get()
}

hart_local! {
    static ref HART: Hart = Hart::new();
}

pub fn init_hart() {}

pub fn init_scheduler() {
    let scheduler = RoundRobinScheduler::new();
    SCHEDULER.init(scheduler);
    let scheduler = get_scheduler();

    let test_program1_buf = program_loader::load_test_program1();
    scheduler
        .add_process(create_process(test_program1_buf))
        .expect("could not schedule test program 1");

    let test_program2_buf = program_loader::load_test_program2();
    scheduler
        .add_process(create_process(test_program2_buf))
        .expect("could not schedule test program 2");
}

pub fn scheduler() -> ! {
    let scheduler = get_scheduler();

    scheduler.scheduler();
}

pub fn get_hart() -> &'static Hart {
    HART.get()
}

pub enum KernelTrapOutcome {
    ResumeKernel(*mut context_switch::CPURegisters),
}

pub enum ExeKernelThreadTrapOutcome {
    YieldToScheduler,
    SwitchKernelThreadFirstTime,
}

pub enum ExeUserTrapOutcome {
    YieldToScheduler,
    ExitProcess(usize /* exit code */),
    FaultProcess(CPUException),
    SwitchToUser,
}

pub struct Hart {
    execution_state: HartExecutionState,
    // make hart struct non-send and non-sync
    _phantom: core::marker::PhantomData<*const ()>,
}
impl Hart {
    const fn new() -> Self {
        Hart {
            execution_state: HartExecutionState::new(),
            _phantom: core::marker::PhantomData,
        }
    }

    pub fn is_in_interrupt_handler(&self) -> bool {
        self.execution_state.is_in_interrupt_handler()
    }

    pub unsafe fn in_kernel_trap_handler_and_switch(
        &self,
        cb: impl FnOnce() -> KernelTrapOutcome,
    ) -> ! {
        self.execution_state.mark_interrupt_handler_entry();
        let outcome = cb();
        match outcome {
            KernelTrapOutcome::ResumeKernel(regs) => {
                self.execution_state.mark_interrupt_handler_exit();
                context_switch::restore_kernel_registers_and_sret(regs);
            }
        }
    }

    pub unsafe fn in_exe_kernel_trap_handler_and_switch(
        &self,
        cb: impl FnOnce() -> ExeKernelThreadTrapOutcome,
    ) -> ! {
        self.execution_state.mark_interrupt_handler_entry();
        let outcome = cb();
        match outcome {
            ExeKernelThreadTrapOutcome::YieldToScheduler => {
                self.execution_state.mark_interrupt_handler_exit();
                unsafe {
                    kernel_thread::switch_to_scheduler_thread();
                }
            }
            ExeKernelThreadTrapOutcome::SwitchKernelThreadFirstTime => {
                self.execution_state.mark_interrupt_handler_exit();
                // FIXME: this could just be restore_kernel_registers_and_sret(&(*tf).regs as *const _);
                // but is that wanted? doesn't seem to work for user processes, might as well do the same for consistency
                kernel_thread::switch_to_kernel_thread_first_time();
            }
        }
    }

    pub unsafe fn in_exe_user_trap_handler_and_switch(
        &self,
        cb: impl FnOnce() -> ExeUserTrapOutcome,
    ) -> ! {
        self.execution_state.mark_interrupt_handler_entry();
        let outcome = cb();
        match outcome {
            ExeUserTrapOutcome::YieldToScheduler => {
                self.execution_state.mark_interrupt_handler_exit();
                process_kernel_thread::switch_to_main(ProcessPollResult::Pending);
            }
            ExeUserTrapOutcome::ExitProcess(exit_code) => {
                self.execution_state.mark_interrupt_handler_exit();
                Self::exit_process(exit_code);
            }
            ExeUserTrapOutcome::FaultProcess(exception) => {
                self.execution_state.mark_interrupt_handler_exit();
                Self::fault_process(exception);
            }
            ExeUserTrapOutcome::SwitchToUser => {
                self.execution_state.mark_interrupt_handler_exit();
                // FIXME: why can't this just be restore_kernel_registers_and_sret?
                process_kernel_thread::switch_to_user_mode();
            }
        }
    }

    unsafe fn exit_process(exit_code: usize) -> ! {
        // TODO: clean up process memory
        // return to scheduler — not using yield_to_scheduler because we do not want the process to change status to runnable
        process_kernel_thread::switch_to_main(ProcessPollResult::Completed(exit_code));
        #[allow(unreachable_code)]
        {
            unreachable!("zombie");
        }
    }

    unsafe fn fault_process(exception: CPUException) -> ! {
        // TODO: clean up process memory
        // return to scheduler — not using yield_to_scheduler because we do not want the process to change status to runnable
        process_kernel_thread::switch_to_main(ProcessPollResult::Failed(exception));
        #[allow(unreachable_code)]
        {
            unreachable!("zombie");
        }
    }

    pub fn get_current_thread_interrupts_status(
        &self,
    ) -> &'static hart_exec_state::ThreadLocal<ThreadInterruptsStatus> {
        current_thread::get_current_thread_interrupts_status()
    }

    // FIXME: gate so that can only be invoked from scheduler context (e.g. tokens)
    pub(self) unsafe fn scheduler_run_worker_thread_for_timeslice(
        &self,
        kernel_thread_ptr: *mut hart_exec_state::KernelThread,
    ) {
        scheduler_thread::run_worker_thread_for_timeslice(kernel_thread_ptr)
    }

    // FIXME: gate so that can only be invoked from scheduler context (e.g. tokens)
    pub(self) unsafe fn scheduler_run_process_for_timeslice(
        &self,
        process_ptr: *mut process::Process,
    ) -> process::ProcessPollResult {
        scheduler_thread::run_process_for_timeslice(process_ptr)
    }

    // FIXME: gate so that can only be invoked from kernel thread context (e.g. tokens)
    pub fn kernel_thread_get_current_kernel_thread(&self) -> *mut hart_exec_state::KernelThread {
        kernel_thread::get_current_kernel_thread()
    }

    // FIXME: gate so that can only be invoked from process kernel thread context (e.g. tokens)
    pub fn process_kernel_thread_get_current_process_ptr(&self) -> *mut process::Process {
        process_kernel_thread::get_current_process_ptr()
    }
}
