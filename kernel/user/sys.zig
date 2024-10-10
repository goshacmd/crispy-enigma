fn syscall(num: usize, arg1: usize) void {
    _ = asm volatile (
        \\ ecall
        : [ret] "={a7}" (-> usize),
        : [num] "{a7}" (num),
          [arg1] "{a0}" (arg1),
    );
}

pub fn print_num(num: usize) void {
    return syscall(1, num);
}

pub fn exit(code: usize) void {
    return syscall(9, code);
}
