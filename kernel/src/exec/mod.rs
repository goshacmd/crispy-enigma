use crate::program_loader;
use crate::riscv::s_csr::Exception as CPUException;
use crate::share::{hart_local, Global};

pub mod context_switch;
mod hart_exec_state;
mod process;
mod scheduler;
pub mod syscall;
mod worker;

use hart_exec_state::{scheduler_thread, CurrentHartInterruptHandlerState};
use process::{create_process, ProcessPollResult};
use scheduler::RoundRobinScheduler;

pub use hart_exec_state::{
    current_thread, kernel_thread, process_kernel_thread, ProcessTrampolineKernelThread,
};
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
    // make hart struct non-send and non-sync
    _phantom: core::marker::PhantomData<*const ()>,
}
impl Hart {
    const fn new() -> Self {
        Hart {
            _phantom: core::marker::PhantomData,
        }
    }

    pub fn is_in_interrupt_handler(&self) -> bool {
        CurrentHartInterruptHandlerState::is_in_interrupt_handler()
    }

    pub unsafe fn in_kernel_trap_handler_and_switch(
        &self,
        cb: impl FnOnce() -> KernelTrapOutcome,
    ) -> ! {
        CurrentHartInterruptHandlerState::mark_interrupt_handler_entry();
        let outcome = cb();
        match outcome {
            KernelTrapOutcome::ResumeKernel(regs) => {
                CurrentHartInterruptHandlerState::mark_interrupt_handler_exit();
                context_switch::restore_kernel_registers_and_sret(regs);
            }
        }
    }

    pub unsafe fn in_exe_kernel_trap_handler_and_switch(
        &self,
        cb: impl FnOnce() -> ExeKernelThreadTrapOutcome,
    ) -> ! {
        CurrentHartInterruptHandlerState::mark_interrupt_handler_entry();
        let outcome = cb();
        match outcome {
            ExeKernelThreadTrapOutcome::YieldToScheduler => {
                CurrentHartInterruptHandlerState::mark_interrupt_handler_exit();
                unsafe {
                    kernel_thread::switch_to_scheduler_thread();
                }
            }
            ExeKernelThreadTrapOutcome::SwitchKernelThreadFirstTime => {
                CurrentHartInterruptHandlerState::mark_interrupt_handler_exit();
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
        CurrentHartInterruptHandlerState::mark_interrupt_handler_entry();
        let outcome = cb();
        match outcome {
            ExeUserTrapOutcome::YieldToScheduler => {
                CurrentHartInterruptHandlerState::mark_interrupt_handler_exit();
                process_kernel_thread::switch_to_main(ProcessPollResult::Pending);
            }
            ExeUserTrapOutcome::ExitProcess(exit_code) => {
                CurrentHartInterruptHandlerState::mark_interrupt_handler_exit();
                Self::exit_process(exit_code);
            }
            ExeUserTrapOutcome::FaultProcess(exception) => {
                CurrentHartInterruptHandlerState::mark_interrupt_handler_exit();
                Self::fault_process(exception);
            }
            ExeUserTrapOutcome::SwitchToUser => {
                CurrentHartInterruptHandlerState::mark_interrupt_handler_exit();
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
}
