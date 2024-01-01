struct Context {
    // TODO: basically a trap frame
    registers: CpuRegisters,
    pc: usize,
}

// use `sscratch` to put ptr to context before running; then in asm code, save trapframe into that addr
// BETTER: push context onto stack, then trap handler can get a pointer to it
fn trap_handler() {
    // no yields, etc here - every trap returns control after completion
    // this way, trap handler can have its own stack per hart, too, and ultimately be able to handle stack overflow
    // implicit: return_to_run_{user/supervisor}

    // note: should panic if an exception occurs in the kernel/scheduler thread itself though
}

// returns when an interrupt occurs. trapinfo will have info about cause of interrupt, etc
// internally, use `sscratch` to store this ptr to trapframe
fn run_user(ctx: *mut Context) -> TrapInfo {
    //

    activate_process_vm();
    switch();
    deactivate_process_vm();
}

fn run_supervisor(ctx: *mut Context) -> TrapInfo {
    //

    switch();
}

struct Task {
    ctx: Context,
}

fn scheduler() {
    loop {
        let mut task: Task;
        let info = run_user(&mut task.ctx);
        match info {
            SysCall(_) => handle_syscall(),
            Timer => continue,
            Exception(_) => abort(),
        }
        // can handle missing pages nicely here as well:
        // Exception(Store) => { create_missing_page(); retry(task); }

        let kernel_worker: Task;
        let info = run_supervisor(&mut kernel_worker.ctx);
        match info {
            Timer => continue,
            Exception => panic!(),
        }
    }
}
