use crate::program_loader;
use crate::share::{hart_local, Global};

pub mod context_switch;
mod hart;
mod process;
mod scheduler;
mod syscall;
mod worker;

use hart::SchedulerCtx;
use process::create_process;
use scheduler::RoundRobinScheduler;

pub use hart::{pause_interrupts, without_interrupts, Hart, InterruptPauseGuard};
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
