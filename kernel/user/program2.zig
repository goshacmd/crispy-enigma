const sys = @import("./sys.zig");

pub fn main() !void {
    var x: usize = 0;

    while (true) {
        x += 1;

        if (x % 50 == 0) {
            break;
        }

        if (x % 10 == 0) {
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
