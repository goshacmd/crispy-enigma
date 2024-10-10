const sys = @import("./sys.zig");

pub fn main() void {
    var x: usize = 5;

    while (true) {
        x += 1;
        if (x % 500000000 == 0) {
            const addr: usize = 800;
            const ptr: *usize = @ptrFromInt(addr);
            ptr.* = 1; // this should raise an exception and kill the process
            break;
        }

        if (x % 100000000 == 0) {
            sys.print_num(x);
        }
    }

    sys.exit(0);
}

fn _start() callconv(.C) void {
    main();
    sys.exit(0);
}

comptime {
    @export(_start, .{ .name = "_start", .linkage = .strong });
}
