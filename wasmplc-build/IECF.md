# iecf - the other compiler

[iecf](https://github.com/wasmplc/iecf) is WasmPLC's own IEC 61131-3
compiler: Rust, no dependencies, portable C99 out. WasmPLC builds with it
when the compiler setting says so (`README.md`, "Which compiler"), to the
same ABI as matiec (`wasmplc-core/spec/abi.md`): a runtime, the server's decoders and
the Workbench read an iecf module as they read any other.

This file is what `MATIEC.md` is for matiec: what the glue relies on, and
what is not there yet. What iecf's C is, and what it asks of a platform,
is iecf's own `docs/c-output.md` - the contract this is built to.

## Getting it

```sh
git clone https://github.com/wasmplc/iecf && cd iecf
cargo build --release          # target/release/iecf
```

`wasmplc-build` finds it by `--iecf-bin`, else `WASMPLC_IECF_BIN` (the server's
`[toolchain] iecf_bin`), else `iecf` on the PATH. Nothing of matiec is
needed for a build with iecf. Tests that need iecf skip without it.

### For a Pi, on an x86-64 PC

iecf has no dependencies, so a Pi's binary is a cross-build away, static
and needing nothing on the Pi - no Rust there (2026-12-04, the bench Pi):

```sh
rustup target add aarch64-unknown-linux-musl
CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER=rust-lld \
    cargo build --release -p iecf-cli --target aarch64-unknown-linux-musl
# target/aarch64-unknown-linux-musl/release/iecf
```

The checker module below is the same file for every CPU. Build both
from one clean commit, copy them into one directory on the server
(`iecf` and `iecf.wasm`), and set `WASMPLC_IECF_BIN` in the server's
settings file.

## In the browser

With iecf the Workbench checks a program as it is typed, by running
iecf's own check in the tab (`wasmplc-core/spec/abi-revision.md` §11, step 6): the
parser, the checker and, as the project comes with its CONFIGURATION,
the code generator, its C dropped - so it shows what a build would say,
a constant expression its type cannot hold or a part of the language
iecf does not compile yet among it (since iecf's `iecf check` runs the
generator, 2026-11-19; the module is then about 1.5 MB, 520 KB
gzipped). The module is built from iecf by the
[wasmplc-toolchain](https://github.com/wasmplc/wasmplc-toolchain) repository (in iecf's
`crates/iecf-wasm` before 2026-12-19), from an iecf checkout at the commit
its `pins.json` names, beside the MicroPython and C checkers:

```sh
cd ../wasmplc-toolchain && ./build.sh    # IECF_DIR=../iecf by default
# dist/iecf-<hash>.wasm, named in dist/manifest.json
iecf/build.sh /tmp/checker                       # or this checker alone, from any commit
# /tmp/checker/stamped.wasm - what the server's package does
```

The server hands it to the Workbench (`GET /toolchain/checker.wasm`,
`spec/API.md` §11a), so it is the iecf that server builds with. It is
found by `[toolchain] iecf_wasm` (`WASMPLC_IECF_WASM`), else beside the
binary: `iecf.wasm` in its directory, or, for `target/release/iecf` in an
iecf checkout, the one the wasmplc-toolchain checkout beside it built
(`wasmplc-toolchain/dist/manifest.json`). **Build both from one commit**: the Workbench checks only when the
module's version is the binary's, and since iecf's `e7dc78d` both say
the commit they were built from - `0.0.1+e7dc78d4cb89` (and the checker
carries it in its `checker.identity` section too), with `.dirty.`
and a hash of the changes not committed - so a module left from another
build is told apart and not used. A build without git says
`0.0.1+unknown` on both sides, which the test cannot tell apart.

What is checked is the project as the build reads it, unassembled: each
ST file under its own name - a diagram as the ST it generates - and the
CONFIGURATION the build would generate as one more file, made by
`wasmplc-build configuration` (`POST /toolchain/configuration`) with the
functions the build's front uses. A POU using an I/O tag or a global
undeclared is iecf's `implicit-externals` there, in place of the
VAR_EXTERNAL the build splices in. A problem is shown in its own file;
one in `globals.gvl`'s lines of the CONFIGURATION against `globals.gvl`;
one in the rest of it against the project. The build stays the
authority - the check refuses nothing.

Without a module, or on a matiec server, nothing is checked as one
types. The Workbench's tests of the module (`workbench/src/lib/iecf/
iecf.test.ts`) need `WASMPLC_IECF_WASM` and skip without it.

## What is where

| File | What |
| --- | --- |
| `src/build/compilers.rs`, `Iecf` | runs `iecf build`, says its diagnostics against the user's files, hands the back the C |
| `wasmplc-build configuration` | the generated CONFIGURATION alone, as JSON, for the Workbench's check |
| `src/iecf_module.rs` | iecf's symbol table made the module's: `wasmplc.symbols`, `wasmplc.tasks`, and `iecf_layout.h` |
| `iecf_glue.c` | the platform iecf's C asks for, and the ABI's exports. The same file for every project |

`iecf build -o DIR project.st` writes `<configuration>.c`, `.h`,
`.symbols.json` and `iecf.h`. One CONFIGURATION is one module; a project
with several is refused.

## How the glue meets the ABI

**The process image, in place** (`wasmplc-core/spec/abi.md` §2a). iecf's C reads and
writes a located variable in the image at each use, byte by byte,
little-endian, a bit as a bit. The glue points iecf's context at `PI[]` -
I, then Q, then M, sized by `<CFG>_I_BYTES` and the two others - and that
is all: no shadow, no copy in or out. `%IX0.3` and `%IB0` are the same
byte because they are the same memory. At `init` the glue sets Q and M to
0 first: iecf writes an address its initial value only where the program
gives one.

**The retain and aux regions, as copies** (§5, §5a). iecf holds a TIME as
32-bit milliseconds, a TOD as 32-bit milliseconds, a DATE and a DT as
32-bit seconds; the ABI has each as IEC's 64-bit nanoseconds (§6). So a
region is a copy, converted value by value: written after every scan,
read back by `write_var` and by a warm start. A STRING[n] is the ABI's
bytes already (n + 1, zero-ended), and every other type is copied as it
is. A subrange's value read back is kept within its limits, which iecf's
JSON gives (`"kind": "subrange"`, since iecf's `1a3ded7`): a write of
200 into an `INT (0..100)` gives 100, a retained value outside them its
nearest limit, as iecf clamps the program's own stores - so the program
never sees a value its type forbids (`iecf_module.rs`). The copy is planned once, at the first `init`, from where each value
is: values copied as they are and laid out alike on both sides - an
array's elements, a structure's fields and the padding between them -
are one block; a time is a conversion of its own; and the blocks and
conversions are sorted by kind, each kind a loop with no test of its own
per value. (Copied value by value through the table, a program's
2000-element array cost the scan three times its own work; 100 timers
four times.) The plan holds 256 blocks and conversions, 3 KB: a
region's values past them are copied one at a time after them, still
each scan. One entry per value was 12 bytes a value, 10 KB for a
program of 844 values - more than the ESP32-S3's one 64 KB page had
room for beside the stack (2026-11-26). A value converted on its own
keeps its places in the plan, not looked up in the table again each
scan, and the values past the plan are found from the first of them,
not by walking the whole table each scan (2026-11-27).

**Only the window a host reads** (`aux_window`, wasmplc-core/spec/abi.md §5a): once the
host names one, the aux region's copy covers just the blocks and
conversions that write in it - a block that crosses its edge copied
where it meets it - and the values past the plan that lie in it; an
empty window copies nothing. What the window holds is worked out when it
is named, not each scan: its blocks and conversions picked into a list
(up to 64; past that each is tested), and each variable's extent in the
region kept with the plan, so a variable outside it is passed over with
one compare. On the bench ESP32-S3 `sfc`'s 3,848 bytes of aux, a 64-byte
window read: 0.60 ms a scan, against 1.13 for the whole region and 0.51
for none (spec/aot-xtensa.md §2.4). A host that never names one gets the whole
region, by the plan as above (`aux_window.rs`).

So that a variable with times among its values is still one block, a
region lays each variable out as iecf's C does - its values in order,
naturally aligned - with a hole of 4 bytes where the C has a time's 32
bits, and the variable's times, the ABI's 64 bits, after its other
values. A hole no value follows is left out, so a lone TIME or an array
of them lies as before. The times stay beside their variable, and not
all at the region's end: a controller sends a watch in windows of 512
bytes (wasmplc-core/spec/abi.md §6), and one variable's values are best read in one.
Annex F's PID holds three times among its 25 values; 30 of them were
copied in 91 blocks and 90 conversions, and are now 30 blocks and the
same conversions - 10.1 to 9.1 us a scan interpreted, where matiec takes
9.6 (`wasmplc-server/benchmarks/compilers/`, 2026-11-18) - for 240 bytes more of the
region (3600). All the times at the region's end would make it 8.6, the
PIDs one block, at the cost of a watch on one of them reading its times
in another window.

**Where a variable is.** iecf's JSON has paths and types and no offsets:
an offset in the context is the C compiler's. iecf's header names each
as a constant - `<CFG>_SYM_<i>` a symbol's, `<CFG>_TYPE_<t>_SIZE` a
type's size, `<CFG>_TYPE_<t>_MEMBER_<m>` a member's offset (iecf's
`c-output.md` §6) - so `src/iecf_module.rs` lays out the *regions* (natural
alignment, as `modkit/src/gen_layout.rs` does) and gives the glue, for each
elementary value, its place in the context as an expression of them:
its symbol's offset, then each step's - an element's index times its
type's size, a member's offset. The C compiler works it out. Nothing
reads iecf's own `<cfg>_symbols` and `<cfg>_types` at run time, so the
linker leaves them out with their names: OSCAT's 169 functions'
program, 966 values, carried 54 KB of tables in the module's memory and
now 12.6 KB, within the one 64 KB page the ESP32-S3's firmware gives a
program beside its 32 KB stack (2026-11-26). That each value is the size
iecf's C gives it is checked as the glue is compiled (`wasmplc_sizes_agree`
in `iecf_layout.h`): the JSON and the C are one build's, and this is the
check that they are. An iecf whose header has no such constants is named
too old.

**The glue's table is the types', not every value's** (`iecf_layout.h`).
A leaf is one value of a type: where it lies from the start of its
variable, or of an array's element, in the context and in the region,
and its stride from one element to the next. A variable is where it
starts, its elements' count and stride, and which leaves are its. The
variables of a type laid out alike in the region share its leaves, and
an array whose every element lies as its first is that element's leaves
and a count; one that does not keeps a leaf per element. The values in
order - variable by variable, element by element, leaf by leaf - are
the ABI's, as `wasmplc.symbols` lists them; the regions are laid out as
before. An array of 200 structures of six values took 48 KB of table and
takes 785 bytes; 40 instances of one block, 844 values, 32 KB and 2.4 KB
(iecf's `tools/bench`, 2026-11-26). A program of variables each of its own type pays a little more than a
leaf per value: OSCAT's, 12.6 KB then 14.1.

**Which variables are symbols** (`wasmplc-core/spec/abi-revision.md` §7): every
variable of iecf's table that is not CONSTANT - a program's, the
configuration's and a resource's globals - an array, a structure and a
function block instance expanded into their elementary values, at any
depth. A block's own VARs are there too, iecf listing them; of a standard
block (TON) iecf lists the inputs and outputs. An element or a field
carries `of`, its array or structure. An enumeration is a symbol of its
base integer with its `values`. Left out, each named in a note at build
time: a type with no row in `wasmplc-core/spec/abi.md` §6 (LTIME, LDATE, LTOD, LDT,
CHAR, WCHAR, WSTRING, a reference), a TIME or a date at an address (in
the image it is iecf's 32 bits), a variable at a `*` address the build
does not fix, and what would take the aux region past the 16384 bytes a
runtime shows.

**A `*` address the build fixes** (`wasmplc-core/spec/abi.md` §2a). iecf lists each
in its JSON's `"partly"` (iecf `c-output.md` §6): by path, its type,
area, byte, bit, and `"placed"` when iecf chose it (its
`auto-addresses` extension, TwinCAT's automatic addressing), not
`VAR_CONFIG`. `src/iecf_module.rs` makes each row a located symbol, as a
symbol with an `"area"` is - `input` or `output` by its area, `placed`
when iecf chose it - and no longer names it skipped. The symbol of
iecf's own table stays `PARTLY`, the address the instance holds; the
glue reads nothing through it, the variable being in the image.

**RETAIN** (§5). A symbol iecf flags RETAIN goes in the retain region: a
`VAR RETAIN`, and a function block instance declared RETAIN. An instance
iecf keeps whole only because its type has a RETAIN variable is flagged
`RETAIN_MEMBERS_ONLY` too (iecf's docs/c-output.md §6): only the values
under the members its type marks RETAIN go in the region, and its other
values are shown as any variable's are. `init` is a cold start (`<cfg>_init`); when
the region's magic word is there it then puts the region's values into
the program and runs `<cfg>_warm`, IEC's warm start, which keeps what is
RETAIN and sets the rest anew - a kept-whole block's other variables
among them. `retain_restore` does the same, so a migrated layout
(`wasmplc-core/spec/abi.md` §5) is a warm start on the migrated values.

**Tasks** (§3). iecf schedules nothing: it writes one function per TASK
and a table of them. The glue runs a tick, the greatest common divisor
of the intervals, and on each tick the tasks whose interval it divides,
in the table's order - `task_run`'s index and `wasmplc.tasks`' order. A
task's time is its tick's, so a tick run late, in a scan that catches up,
sees the time it was due at. `wasmplc.tasks` carries `priority` beside
`name`, `interval_us` and `divisor`. The current-task marker, the ran
mask and the run counter are kept around each call - nothing is patched.

**A fault says where.** iecf checks a division, an index and a
reference before using them; on a fault the task stops and the context
says which POU and line. The glue copies the regions out, writes
`division by zero in MAIN, line 7` into the module's log ring
(`log_offset`, `log_len`) and traps; the runtime takes the ring's last
line as the fault's reason. An overflow or a conversion that does not
fit is a flag in iecf, not a fault: the program carries on, and the glue
does not report it yet.

## A chart, and its manual mode

A chart's steps and actions are symbols (`IDLE.X`, `IDLE.T`, an action's
`Q` and `A`), watched and not written: `write_var` refuses them. A
step's `X` carries the flag `sfc-step` and an action's `Q`
`sfc-action`, as with matiec, and the steps in symbol order are the
manual mode's index space (`spec/debugging.md` §2).

The three exports of that mode are the glue's, over iecf's own hold
(its `docs/c-output.md` §3, in iecf since 2026-11-15 - an older iecf
does not build with this glue): `wasmplc_sfc_manual` sets
`ctx->sfc_hold`, under which no chart clears a transition, and
`wasmplc_sfc_set_step` enters or leaves a step with iecf's
`iecf_step_enter` and `iecf_step_leave`. **A step moved by hand is a
step entered**: its time starts at zero and its edge actions run - a P
action twice, the pulse and its final scan. Under matiec a manual move
runs no P, P1 or P0 action (the limit pinned by `test_sfc_manual_mode`
in `pipeline.rs`); `iecf_module.rs` has the same test with iecf's
answer. A cold or warm start frees the charts.

## Python tasks

A project's Python tasks (`spec/languages.md` §4, `PYTHON.md`) build
with iecf as they do with matiec: the same generated `py_bridge.c`, the
same MicroPython, setjmp/longjmp built as wasm exceptions the same way
(`PYTHON.md` §2a). What differs is on this side
of the seam (`wasmplc-build`, a compiler's `time_base` and
`needs_a_program`):

- **The tick.** A Python task stays a TASK of the CONFIGURATION, with
  no program. iecf lists it in its task table, so the glue's tick - the
  greatest common divisor of every TASK's interval - counts it, and its
  divisor is read there. The glue runs the IEC tasks of a tick, then
  `wasmplc_py_tick`.
- **No idle PROGRAM.** iecf takes a RESOURCE whose tasks have no
  program, so a project that is all Python gets nothing added.
- **RETAIN keys** are fields of the retain region after iecf's own
  values (`iecf_module.generate`, `py_retain`), which only the bridge
  reads and writes; the glue's copies do not touch them.
- **One log ring.** With Python in the module the ring is the HAL's
  (`mpy/wasmplc_hal.c`), and the glue says an IEC fault into it.
- **`io` is the image itself.** iecf's code uses the image in place, so
  a Python task reads what the IEC tasks of the same tick just wrote,
  and what it writes is there for them in the next. With matiec it reads
  the image as last published, a scan behind (`iecf_py.rs` has 92
  where `py_tasks.rs` has 90).

Statement stepping (`--py-debug`) works the same: the glue keeps the
tick a breakpoint stopped - and, iecf having a hook before each ST
statement, the ST files stop in the same build ("ST breakpoints",
below).

## ST breakpoints

`wasmplc-build st --debug` with iecf is a debug build whose ST statements
stop (`spec/debugging.md` §2c) - beside Python's, in a project with
Python tasks: one debugger in the module (`wasmplc-core/spec/abi.md` §2b).

- `iecf build --debug` puts `IECF_STEP` before each statement and lists
  the lines it can stop at (its `docs/c-output.md` §9).
- `iecf_glue.c` under `WASMPLC_ST_DEBUG` is the hook, `iecf_debug_step`:
  the Python bridge's control block and exports (`wasmplc_dbg_ctl_offset`,
  `wasmplc_dbg_resume`, `wasmplc_dbg_enum`), its own stack of running POUs
  for the depth, and the stop - `wasmplc_pause()` of
  `mpy/eh/wasm_eh_setjmp.c`, the replay debugger (`PYTHON.md` §10a),
  which a build with no Python compiles without MicroPython
  (`src/build/compilers.rs`). The tick's tasks run under the drive
  (`tick_tasks`, never inlined into `scan`): a stop longjmps out of the
  tick and leaves `scan` with the tick and its time kept, and the resume
  restores the memory the tick started with, replays it up to the
  statement that stopped, and finishes it.
- The program is then built with wasm exceptions (the stop is a
  longjmp) and goes through wasm-opt's pass, as a program with Python
  tasks does. Until 2026-12-20 the stop was an Asyncify unwind, which
  needed the Asyncify pass with the glue's functions as roots.
- `--source-map` says which lines of the source are which of the user's
  files; `src/iecf_module.rs` keeps the files that have a statement, at most
  16, as `wasmplc.debug`'s `files` and as line ranges in `iecf_layout.h`.
- `task_run` - a profile's run of one task - never stops: nothing could
  resume it there.
- **With Python tasks** the control block (`wasmplc_dbg.h`), its offset
  and the frame listing are the bridge's, and the glue's hook tests and
  writes the same block. `wasmplc.debug`'s `files` are Python's and then
  ST's, so the hook's file index starts after them (`DBG_FILE_BASE`),
  16 files together. `wasmplc_dbg_resume` is the glue's: for a stop in
  the IEC tasks it finishes them and runs the tick's Python tasks, as
  `scan` does; for one in Python it is the bridge's
  (`wasmplc_py_dbg_resume`). The glue copies the regions out at a stop in
  Python too, so the host reads what the IEC tasks of the tick left.
  `iecf_both_debug.rs`.

A production build has none of this: no hook, no pass, no export
(`iecf_debug.rs`).

## Taken from iecf's C, not its JSON

Nothing. The image's sizes and the task table were read from the C
until iecf's `9ff9c2a` put them in the JSON (`"image"`, `"tasks"`), and
whether the program names a hierarchical address (`%IX1.2.3`, refused,
`wasmplc-core/spec/abi.md` §2a) - from a slot `H_<k>` in `<cfg>.h` - until
`b5a715b` listed them (`"addresses"`, c-output.md §6). An iecf
older than that is refused by name.

## Extensions

A build is IEC 61131-3 as Ed.3 has it, iecf's extensions off. The
server's `[toolchain] iecf_extensions` (`WASMPLC_IECF_EXTENSIONS`, commas
between; `wasmplc-build --iecf-extension`, repeatable) switches some on for
every build: a name of iecf's `docs/extensions.md`, or a pack -
`codesys`, every one that code written for CODESYS and TwinCAT uses,
as iecf's `docs/extensions.md` lists them (`STRING(20)`, `REFERENCE TO`,
`POINTER TO` and `ADR`, `VAR_IN_OUT CONSTANT`, `COLOR.yellow`, `JMP`, a
global used undeclared, ...). The
Workbench's check switches on the same ones (`GET /toolchain`
`extensions`), so it says what a build would. A name iecf has not is
refused: `wasmplc-build toolchain` exits with iecf's list of them, and the
Workbench then checks nothing. matiec has no extensions; the setting is
iecf's alone.

## Where a program behaves differently

`wasmplc-compare` builds one project with both compilers and compares
them scan by scan (`README.md`, "`wasmplc-compare`"). What it has found in
`examples/`, each iecf's reading of IEC 61131-3 and the vendors
(iecf's `docs/dependencies.md`), none a fault of either glue:

- **A chart's actions** run from the scan after their step is entered
  (the actions, then the transitions, as CODESYS and TwinCAT), and an
  action runs once more after its Q falls - a P action therefore twice.
  matiec tests the transitions first, runs the actions of the steps
  active after them in the same scan, and has no final scan.
  `demo_sfc.st`: `running` is one scan later, `entries` counts two an
  entry.
- **Two variables at one address** (`dout0 AT %QX0.0`, `pv AT %QW0`)
  are one memory: a write to one is read through the other in the same
  scan. With matiec each is its own variable, copied to the image after
  the scan, the later copy over the earlier. `demo_switch.st`.
- **`*_TO_STRING`**: a bit string in decimal (`'255'`; matiec
  `'16#ff'`), a TOD's fraction as milliseconds and only when not 0
  (`'TOD#12:34:56.500'`; matiec `.500000`). `demo_to_string.st`.
- **A division by zero faults wherever it is written**: `a / b`,
  `DIV(a, b)` with its EN wired or not, the FBD and LD **DIV** block,
  and a REAL, LREAL or TIME divided by 0 or 0.0; the task stops and the
  fault names the POU and line. Only `MOD` by 0 is 0 (Ed.3 Table 29),
  and `DIV` called with its ENO connected gives 0 and ENO FALSE, the
  task going on (PLCnext's and Siemens's way, decided 2026-12-16).
  With matiec `DIV` and the blocks give 0, a REAL an infinity, a TIME
  `T#-1s` - its departures from Ed.3, which is the answer
  (`spec/standard-functions.md` §2b; `wasmplc/docs/usage.md`, "When a
  program divides by zero").
- **A TIME is 32-bit milliseconds**, `T#-24d20h31m23s648ms` to
  `T#24d20h31m23s647ms`, and a literal finer than a millisecond
  (`T#100us`) is refused; matiec's TIME holds seconds and nanoseconds.
  **TIME to and from a number** - `TIME_TO_DINT`, `TIME_TO_REAL`,
  `DINT_TO_TIME`, `TO_TIME(n)` - is refused (E0013): Ed.3 defines none,
  and iecf's extension for them (`time-number-conversions`, in
  milliseconds) is not switched on. A program makes a TIME with `T#1ms *
  n`. matiec counts such a conversion in seconds (`MATIEC.md`).
- **A REAL's SIN, COS, EXP, LN, SQRT, ..., EXPT and ATAN2** are worked
  out in single precision (`wasmplc-build` defines iecf's
  `IECF_REAL_FLOAT_MATH`; `sinf` and the others from `libm/`), where
  matiec works them out in double and rounds: a result may differ in
  its last bit, within one unit in the last place of a REAL either way.
  On an ESP32-S3, with float instructions and none for a double, a
  REAL benchmark runs 333 -> 47.8 ms a scan. An LREAL's are double with
  both. The module is one for every target, so a simulator and a
  controller give the same results.
- **A DT holds whole seconds**: a DT literal with a fraction of a second
  is refused (E0020); matiec's DT keeps nanoseconds.
- **Instruction List** is not compiled (Ed.4 removed it); iecf says so.
- **A Python task's `io`** reads what the IEC tasks of its own tick
  wrote; with matiec, what the scan before published ("Python tasks").
- **Before the first scan** an iecf module already shows its variables'
  initial values in the retain and aux regions; a matiec module shows
  zeros until it has run once. The comparison starts after scan 1.

## Not yet

- **SINGLE tasks, an INTERVAL that is a variable, a PROGRAM with no
  TASK**: refused by name. The ABI's scope is INTERVAL tasks (§3).
- **Hierarchical addresses** (`%IX1.2.3`): refused, as with matiec.
- The Linux scan engine files a module's log ring under the source
  `python` in the device log, whatever wrote it; the fault's reason
  itself is right.
