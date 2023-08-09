use crate::process::{Process, ProcessStatus};
use crate::trap::switch_to_main_kernel_thread;

type SyscallHandler = fn(process: &mut Process) -> usize;

fn find_handler(a7: usize) -> Option<SyscallHandler> {
    match a7 {
        // print line
        1 => Some(handle_sys_print),
        // exit
        9 => Some(handler_sys_exit),
        _ => None,
    }
}

// TODO: more complete set of well designed syscalls
pub fn handle_syscall(process: &mut Process) {
    // a7 is going to be syscall ID, a0-a6 are syscall arguments

    let trapframe = process.trapframe_mut();

    match find_handler(trapframe.a7) {
        Some(handler) => {
            let return_code = handler(process);
            // put syscall return value into a0 when done
            process.trapframe_mut().a0 = return_code;
        }
        None => {
            println!("unknown syscall code {}", trapframe.a7);
            trapframe.a0 = 999; // fixme: -1?
        }
    }
}

// arg 0 - number to print
// arg 1-6 - unused
fn handle_sys_print(process: &mut Process) -> usize {
    let a0 = process.trapframe().a0;
    println!("print call: {}", a0);
    return 0;
}

// arg 0 - exit code
fn handler_sys_exit(process: &mut Process) -> usize {
    let exit_code = process.trapframe().a0;

    println!("exiting");
    // TODO: clean up?
    process.status = ProcessStatus::Dead;
    // return to scheduler — not using yield_to_scheduler because we do not want the process to change status to runnable
    switch_to_main_kernel_thread(process);
    // will never return
    println!("zombie");
    loop {}
}
