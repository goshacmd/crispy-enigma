use super::process::ProcessRunnable;

pub enum SyscallOutcome {
    Proceed,
    Exit(usize /* exit code */),
}

enum HandlerOutcome {
    Return(usize /* return code */),
    Exit(usize /* exit code */),
}

type SyscallHandler = unsafe fn(process: *mut ProcessRunnable) -> HandlerOutcome;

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
pub unsafe fn handle_syscall(process: *mut ProcessRunnable) -> SyscallOutcome {
    // a7 is going to be syscall ID, a0-a6 are syscall arguments

    let trapframe = unsafe { (*process).trapframe_ptr() };

    match find_handler(unsafe { (*trapframe).regs.a7 }) {
        Some(handler) => {
            let outcome = unsafe { handler(process) };
            match outcome {
                HandlerOutcome::Return(return_code) => {
                    // put syscall return value into a0 when done
                    unsafe {
                        (*trapframe).regs.a0 = return_code;
                    }
                    SyscallOutcome::Proceed
                }
                HandlerOutcome::Exit(exit_code) => SyscallOutcome::Exit(exit_code),
            }
        }
        None => {
            unsafe {
                println!("unknown syscall code {}", (*trapframe).regs.a7);
                (*trapframe).regs.a0 = 999; // fixme: -1?
            }
            SyscallOutcome::Proceed
        }
    }
}

// arg 0 - number to print
// arg 1-6 - unused
unsafe fn handle_sys_print(process: *mut ProcessRunnable) -> HandlerOutcome {
    unsafe {
        let trapframe = (*process).trapframe_ptr();
        let a0 = (*trapframe).regs.a0;
        println!("print call (pid {}): {}", (*process).pid, a0);
    }
    HandlerOutcome::Return(0)
}

// arg 0 - exit code
unsafe fn handler_sys_exit(process: *mut ProcessRunnable) -> HandlerOutcome {
    let exit_code = unsafe {
        let trapframe = (*process).trapframe_ptr();
        (*trapframe).regs.a0
    };
    HandlerOutcome::Exit(exit_code)
}
