use crate::exec::hart_exec_state::UserProcessKernelThreadTrapCtx;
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
    current_thread, HartExecutionState, KernelThreadTrapCtx, SchedulerCtx, SchedulerTrapCtx,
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

pub fn scheduler(scheduler_ctx: SchedulerCtx) -> ! {
    let scheduler = get_scheduler();

    scheduler.scheduler(scheduler_ctx);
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
        let scheduler_trap_ctx = SchedulerTrapCtx::enter(&self);
        let outcome = cb();
        match outcome {
            KernelTrapOutcome::ResumeKernel(regs) => scheduler_trap_ctx.resume_kernel(regs),
        }
    }

    pub unsafe fn in_exe_kernel_trap_handler_and_switch(
        &self,
        cb: impl FnOnce(*mut hart_exec_state::KernelThread) -> ExeKernelThreadTrapOutcome,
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

    pub unsafe fn in_exe_user_trap_handler_and_switch(
        &self,
        cb: impl FnOnce(*mut process::Process) -> ExeUserTrapOutcome,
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

    pub fn get_current_thread_interrupts_status(
        &self,
    ) -> &'static hart_exec_state::ThreadLocal<ThreadInterruptsStatus> {
        current_thread::get_current_thread_interrupts_status()
    }

    pub fn _construct_scheduler_ctx_(&'static self) -> SchedulerCtx {
        unsafe { SchedulerCtx::new(&self) }
    }
}
