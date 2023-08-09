use crate::trap::Trapframe;

type SyscallHandler =
    fn(a0: usize, a1: usize, a2: usize, a3: usize, a4: usize, a5: usize, a6: usize) -> usize;

fn find_handler(a7: usize) -> Option<SyscallHandler> {
    match a7 {
        // print line
        1 => Some(handle_sys_print),
        _ => None,
    }
}

// TODO: more complete set of well designed syscalls
pub fn handle_syscall(trapframe: &mut Trapframe) {
    // a7 is going to be syscall ID, a0-a6 are syscall arguments

    match find_handler(trapframe.a7) {
        Some(handler) => {
            // put syscall return value into a0 when done
            trapframe.a0 = handler(
                trapframe.a0,
                trapframe.a1,
                trapframe.a2,
                trapframe.a3,
                trapframe.a4,
                trapframe.a5,
                trapframe.a6,
            )
        }
        None => {
            println!("unknown syscall code {}", trapframe.a7);
            trapframe.a0 = 999; // fixme: -1?
        }
    }
}

// arg 0 - number to print
// arg 1-6 - unused
fn handle_sys_print(
    a0: usize,
    a1: usize,
    a2: usize,
    a3: usize,
    a4: usize,
    a5: usize,
    a6: usize,
) -> usize {
    println!("{}", a0);
    return 0;
}
