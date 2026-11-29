use crate::program_loader;
use crate::riscv::s_csr::Exception as CPUException;
use crate::share::{hart_local, Global};

pub mod context_switch;
mod hart_exec_state;
mod process;
mod scheduler;
pub mod syscall;
pub mod worker;

use process::{create_process, ProcessPollResult};
use scheduler::RoundRobinScheduler;

pub use hart_exec_state::{
    current_thread, kernel_thread, process_kernel_thread, scheduler_thread,
    ProcessTrampolineKernelThread,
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

pub fn switch_to_scheduler() -> ! {
    process_kernel_thread::switch_to_main(ProcessPollResult::Pending);
}

pub fn yield_kernel_thread_to_scheduler() -> ! {
    unsafe {
        kernel_thread::switch_to_scheduler_thread();
    }
}

pub fn exit(exit_code: usize) -> ! {
    // TODO: clean up process memory
    // return to scheduler — not using yield_to_scheduler because we do not want the process to change status to runnable
    process_kernel_thread::switch_to_main(ProcessPollResult::Completed(exit_code));
    // will never return
    println!("zombie");
    loop {}
}

pub fn fault(exception: CPUException) -> ! {
    // TODO: clean up process memory
    // return to scheduler — not using yield_to_scheduler because we do not want the process to change status to runnable
    process_kernel_thread::switch_to_main(ProcessPollResult::Failed(exception));
    // will never return
    println!("zombie");
    loop {}
}

pub fn get_hart() -> &'static Hart {
    HART.get()
}

pub struct Hart {}
impl Hart {
    const fn new() -> Self {
        Hart {}
    }

    pub fn is_in_interrupt_handler(&self) -> bool {
        hart_exec_state::is_in_interrupt_handler()
    }

    pub fn mark_interrupt_handler_entry(&self) {
        hart_exec_state::mark_interrupt_handler_entry();
    }

    pub fn mark_interrupt_handler_exit(&self) {
        hart_exec_state::mark_interrupt_handler_exit();
    }
}
