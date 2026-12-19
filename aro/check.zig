//! C's checker: Aro, the C front end shipped inside zig (the zig in
//! pins.json), preprocessing, parsing and type-checking one file for
//! wasm32-freestanding, the target zig compiles freestanding C for. Diagnostics go to
//! stderr as `file:line:column: error: message`; exit 0 when there is no
//! error, 1 otherwise, 2 for a wrong call.
//!
//!   check [-D/-I/-std options] file.c
//!
//! Aro's own headers (stdint.h, stdbool.h, ...) are built in and served from
//! memory, so the checker needs no files besides the program's own.
const std = @import("std");
const Io = std.Io;
const aro = @import("aro");
const headers = @import("headers");

/// Where the built-in headers seem to be: Aro's resource directory.
const resource_dir = "/aro";

pub fn main(init: std.process.Init) !void {
    const gpa = init.gpa;
    const arena = init.arena.allocator();
    const io = init.io;
    const given = try init.minimal.args.toSlice(arena);
    if (given.len < 2) {
        std.debug.print("usage: check [options] file.c\n", .{});
        std.process.exit(2);
    }
    var args: std.ArrayList([]const u8) = .empty;
    try args.appendSlice(arena, &.{ given[0], "-resource-dir", resource_dir, "--target=wasm32-freestanding", "-fsyntax-only" });
    try args.appendSlice(arena, given[1..]);

    var stderr_buf: [4096]u8 = undefined;
    var stderr = Io.File.stderr().writer(io, &stderr_buf);
    var diagnostics: aro.Diagnostics = .{ .output = .{ .to_writer = .{ .mode = .no_color, .writer = &stderr.interface } } };
    defer diagnostics.deinit();

    var comp = try aro.Compilation.init(.{ .gpa = gpa, .arena = arena, .io = io, .diagnostics = &diagnostics, .environ_map = init.environ_map });
    defer comp.deinit();
    // The headers, under the paths the include search resolves to: Aro
    // looks a path up among the sources it holds before the file system.
    for (headers.files) |h| {
        const path = try std.fmt.allocPrint(arena, resource_dir ++ "/include/{s}", .{h.name});
        _ = try comp.addSourceFromOwnedBuffer(path, try gpa.dupeSentinel(u8, h.data, 0), .system);
    }
    var d: aro.Driver = .{ .comp = &comp, .diagnostics = &diagnostics, .aro_name = given[0] };
    defer d.deinit();
    var tc: aro.Toolchain = .{ .driver = &d };
    defer tc.deinit();

    var macro_buf: std.ArrayList(u8) = .empty;
    defer macro_buf.deinit(gpa);
    var discard_buf: [256]u8 = undefined;
    var discarding: Io.Writer.Discarding = .init(&discard_buf);
    _ = try d.parseArgs(&discarding.writer, &macro_buf, args.items);
    const content = try macro_buf.toOwnedSliceSentinel(gpa, 0);
    const user_macros = try comp.addSourceFromOwnedBuffer("<command line>", content, .user);
    if (d.inputs.items.len != 1) {
        std.debug.print("check: expected one input file\n", .{});
        std.process.exit(2);
    }
    const source = d.inputs.items[0];

    tc.discover() catch {};
    try tc.defineSystemIncludes();
    try comp.initSearchPath(d.includes.items, false);
    const builtin_macros = try comp.generateBuiltinMacros(d.system_defines);

    var pp = try aro.Preprocessor.init(&comp, .{ .base_file = source.id });
    defer pp.deinit();
    try pp.preprocessSources(.{ .main = source, .builtin = builtin_macros, .command_line = user_macros, .imacros = d.imacros.items, .implicit_includes = d.implicit_includes.items });
    var tree = try pp.parse();
    defer tree.deinit();
    try stderr.interface.flush();
    std.process.exit(if (diagnostics.errors != 0) 1 else 0);
}
