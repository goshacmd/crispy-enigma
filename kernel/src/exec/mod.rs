use core::cell::Cell;

use crate::arch::get_hartid;
use crate::program_loader;
use crate::riscv::s_csr::{self, Exception as CPUException, STrap};
use crate::share::{hart_local, Global};
use crate::trap::{InterruptResult, InterruptsStatus};

pub mod context_switch;
mod hart_exec_state;
mod process;
mod scheduler;
pub mod syscall;
mod worker;

use context_switch::CPURegisters;
use hart_exec_state::{
    HartExecutionState, KernelThreadTrapCtx, SchedulerCtx, SchedulerTrapCtx,
    UserProcessKernelThreadTrapCtx,
};
use process::{create_process, ProcessPollResult};
use scheduler::RoundRobinScheduler;
use syscall::{handle_syscall, SyscallOutcome};

pub use process::{ProcessId, ProcessRunnable};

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
        cb: impl FnOnce(*mut hart_exec_state::KernelThreadRunnable) -> ExeKernelThreadTrapOutcome,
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
        cb: impl FnOnce(*mut process::ProcessRunnable) -> ExeUserTrapOutcome,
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

    pub fn get_interrupts_status(&self) -> &Cell<InterruptsStatus> {
        self.execution_state.get_interrupts_status()
    }

    pub fn _construct_scheduler_ctx_(&'static self) -> SchedulerCtx {
        unsafe { SchedulerCtx::new(&self) }
    }
}
