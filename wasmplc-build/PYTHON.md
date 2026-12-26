# Python soft-task internals - a reference

How a `.py` task file becomes part of a running module, one layer down
from `README.md`'s "Python tasks" section - the sibling of
`MATIEC.md`, and the same rule applies: if you are touching
`src/py_tasks.rs`, `matiec_glue.c`'s `WASMPLC_HAS_PY` blocks, or anything
under `wasmplc-toolchain/wasmplc-build/mpy/`, read this first. `spec/languages.md` §4 carries
the design record and the measurements; `wasmplc-server/benchmarks/python_inscan/` and
`wasmplc-server/benchmarks/python_mixed/` are the evidence this design rests on.

## 1. What is inside a mixed module

One ordinary wasm32 module, zero imports, containing three compilation
groups linked together:

- matiec's output + the usual glue/bridges (identical to a pure ST
  build);
- the MicroPython VM (`wasmplc-toolchain/wasmplc-build/mpy/micropython_embed/`, generated C -
  see §8) plus `wasmplc-toolchain/wasmplc-build/mpy/wasmplc_hal.c` and the setjmp/longjmp
  runtime, `wasmplc-toolchain/wasmplc-build/mpy/eh/` (§2a);
- the generated `py_bridge.c` (`py_tasks.generate_py_bridge`): frozen
  bytecode blobs, the task table, the `io`/`retain` binding tables, the
  VM lifecycle, and the entry points the glue calls.

The whole module then goes through Binaryen's wasm-opt (`-Os`, wasm
exceptions enabled) and is AOT-compilable by the WasmPLC WAMR fork's
wamrc like any other. scan engine cannot tell it from a pure ST
module except by its optional exports - which is the point.

## 2. Asyncify setjmp - what Python was built on until 2026-12-20

MicroPython implements exceptions (and its conservative-GC register
spill) with `setjmp`/`longjmp`, which core wasm cannot express. The
usual lowering is the wasm exception-handling proposal, which WAMR
supported only in its legacy classic-interpreter form - taking AOT with
it. So until 2026-12-20 `wasmplc-toolchain/wasmplc-build/mpy/asyncify_setjmp.c`
(ruby.wasm's design) implemented setjmp on Binaryen's Asyncify instead:
unwinding the instrumented call stack into a buffer and rewinding it was
a captured context, and the module stayed plain core wasm. That file,
its `setjmp.h`, the `wasm-opt --asyncify` pass and its root lists are
gone; §2a is what replaced them. What it was, because measurements in
this file and in `spec/languages.md` §4 were made with it:

- Every entry point that could reach Python ran its body through
  `asyncify_drive()` and had to be an UNINSTRUMENTED root - the unwind
  stopped at the first uninstrumented frame, where the drive loop
  serviced the unwind/rewind round trips. The roots were listed by NAME
  in `src/build/mod.rs` (`ASYNCIFY_ROOTS`): renaming one, or stripping
  the name section before the pass, silently instrumented it and the
  module trapped on its first Python exception. The drive and the
  debugger's two calls kept this runtime's names (`asyncify_drive`,
  `wasmplc_asyncify_paused`, `wasmplc_asyncify_resume`) until
  2026-12-20; they are `wasmplc_drive`, `wasmplc_paused` and
  `wasmplc_resume` now.
- Asyncify instrumented only call chains that could reach an unwind:
  382 of 523 functions in `wasmplc-server/benchmarks/python_mixed/`,
  every one MicroPython's, and the ST scan path none. But it doubled the
  VM's code and cost every call, and a `jmp_buf` held an 8 KB copy of the
  stack, so the wasm stack was 256 KB and Python recursion stopped at 26
  levels.
- The GC's soundness was a consequence of the same mechanism:
  `MICROPY_GCREGS_SETJMP` made the collector's register spill a setjmp,
  and an Asyncify setjmp wrote every instrumented frame's wasm locals
  into linear memory right where the collector scanned. With wasm
  exceptions nothing does that, which is why §2a's collector rule exists.

## 2a. setjmp/longjmp as wasm exceptions - the mechanism everything Python rests on

Every program with Python tasks is built this way (since 2026-12-20; it
was the opt-in `--wasm-eh`, before that `--py-eh`, from 2026-12-19).
§2's premise, that WAMR has exception handling only in the classic
interpreter, is not true of WasmPLC's WAMR fork: from tag
`WAMR-2.4.6-wasmplc.6` it runs legacy wasm exceptions in AOT
(`doc/aot_exception_handling.md` there), and in its interpreter when
built with `WAMR_BUILD_EXCE_HANDLING=1`, as every WasmPLC runtime is.
So MicroPython's setjmp is what clang makes of it with
`-mexception-handling -mllvm -wasm-enable-sjlj`: a `try` around the code
after the setjmp, and a `throw` for longjmp. Nothing is saved or
rewound, so a `jmp_buf` is four words.

**In Wasm 3.0's form since 2026-12-22**: `-mllvm
-wasm-use-legacy-eh=false` beside those, so the `try` is a `try_table`
and a rethrow a `throw_ref` (16 and 7 in MicroPython, 0.1% more code),
and wasm-opt is given `--enable-reference-types`, without which binaryen
refuses an `exnref`. The two forms give the same results at the same
speed on every engine (wasmplc-core spec/wamr-changes.md). Toolchains will
drop the legacy one; WAMR runs the new one from `WAMR-2.4.6-wasmplc.7`, so
the module carries `wasmplc.requires` `{"exceptions": "exnref"}` and a
server sends it only to a controller whose CAPS list `exnref` in
`artifact.exceptions` (spec/API.md §2). For a controller on older
firmware a project says `"exceptions": "legacy"` in its wasmplc.json (or
a build is given `--exceptions legacy`), and gets the old form and no
section. The browser's build follows when it is pinned to this toolchain:
its clang knows only the compile commands it was generated for
(wasmplc-toolchain clang/gen-cc.mjs), and its wasm-opt only the
features it lists (js/src/wasm-opt.js).

The code is `src/build/wasm_eh.rs`, named for the mechanism and not for
Python: any language VM that raises with longjmp (Lua, Berry, mruby,
Duktape) would build the same way; today MicroPython is the only one.
The runtime half is `mpy/eh/`. A controller whose WAMR lacks wasm
exceptions refuses such a program rather than misrunning it: a stock
wamrc or WAMR loader stops at the tag section ("invalid section id"),
and a stock runtime refuses a fork-compiled `.aot` for its missing
`aot_exce_*` symbols. There is no fallback to Asyncify: a
controller needs firmware on that tag. Every debug build, with or without
Python, stops by replay on the same runtime (§10a).

What it is, against §2's Asyncify and §8:

- **The setjmp runtime** is a few lines: `__wasm_setjmp`,
  `__wasm_setjmp_test` and `__wasm_longjmp` (a `throw` with the
  `__c_longjmp` tag, which the runtime defines in assembly because
  nothing else does) - `mpy/eh/wasm_eh_sjlj.c`, with the drive in
  `mpy/eh/wasm_eh_setjmp.c`. No roots, no removelist, no drive loop: an
  unwind is the engine's own.
- **GC soundness rests on WHEN it collects.** §2's argument (an Asyncify
  setjmp put every frame's locals in linear memory, where the collector
  scanned) does not hold here: wasm locals are invisible to a conservative
  scan. So no collection runs while any Python frame is live. Any request
  made during a run (MicroPython's own retry when an allocation fails,
  `gc.collect()`) only sets a flag; `wasmplc_drive` collects after the
  entry returns, if a request was made or the heap's highest used block
  is past three quarters. The argument, and how it was tested:
  - *When:* the collector (`wasmplc_gc_collect_now`) is called from two
    places only - `gc_collect()` when no drive is active, and
    `wasmplc_drive` after the entry returned at depth 0.
  - *Every way into Python is a drive:* the bridge's entries (`init`,
    task runs, `wasmplc_py_globals`, `wasmplc_dbg_enum`) all run their
    bodies through `wasmplc_drive`, and every other bridge function that
    calls MicroPython (`pi_load`, `pi_store`, `py_fault`, the trace
    callback) is reached only from inside one.
  - *What is live then:* the export and `wasmplc_drive` (§2), neither holding
    a Python object; everything else is reachable from what the
    collector scans - MicroPython's root pointers, `__main__`'s globals
    (which hold each task's dict) and `sys.modules` (each library).
  - *Tested to fail if wrong* (`aot-eh/tests/gc_soundness.sh`): freed
    blocks filled with 0xA5, so a dangling pointer traps on first use; a
    collection after EVERY entry; four programs (exceptions, generators,
    recursion, allocation) for 300-3,000 scans on V8, WAMR x86-64 and
    i386 - state identical to the reference build every time. A control
    build that collects in the middle of runs (every 8 allocations) fails
    on all four and all three engines (the two inspected trap during
    `init`), so the test does see the bug it is for.
  - *Not covered:* an entry that traps leaves the drive depth at 1, so
    that instance never collects again. It is faulted by then.
  - *Found on the way, in every build, and fixed:* `py_scan_fn[t]`, the
    C array the bridge calls each task's `scan` through, was not scanned
    by the collector; only the task's dict rooted the function. A
    program whose `scan()` rebinds its own name (`global scan; scan =
    other`) left a dangling pointer, which Asyncify builds survived
    until the freed block was reused. `init` now also stores the
    functions, as a tuple, in `__main__`'s globals (`__wasmplc_scan__`),
    so a task keeps calling the `scan` it had at init, as before.
    Checked with the poisoning collector: 3,000 scans, 157 collections,
    no fault; without the tuple, the same build traps.
- **One change to MicroPython's `py/vm.c`.** clang's EH lowering demotes
  every value live into the catch to a stack slot, stored before every
  call that may throw (the fork's note, "Results"). `mp_execute_bytecode` calls
  `nlr_push` and runs the bytecode loop in one function, which made that
  13 values before each of 79 calls. `aot-eh/split_vm.py` generates a
  copy of `vm.c` in which `mp_execute_bytecode` only owns `nlr_push` and
  calls the loop in a second function: 142 stores instead of 1,159.
  `wasm_eh::split_vm` writes that copy into each build (the same output as
  the prototype's `split_vm.py`, checked by a test); every replacement
  must match exactly, so a changed `vm.c` fails the build. It refuses
  (`#error`) configurations with `MICROPY_STACKLESS`, threads or
  `sys.settrace`, which ours do not use. wasm-opt then inlines the loop
  back into its one caller; the stores LLVM no longer made stay gone.
- **The wasm stack is 32 KB, not Asyncify's 256 KB** (§2). With
  Asyncify a Python call level cost about 8.9 KB of wasm stack; with EH
  about 110 bytes. At 32 KB, with the recursion limit
  (`WASMPLC_PY_STACK_LIMIT`) at 24 KB, unbounded recursion ends in a
  catchable `RuntimeError` at depth 217 (Asyncify: 26). The program's
  linear memory went from 6 pages (384 KB) to 2 (128 KB).
- **Debug builds stop by replay** (§10a). Asyncify's pause suspended the
  VM mid-statement by unwinding it and came back by rewinding, which an
  exception cannot do. So a stop leaves the run, and a resume runs it
  again from a snapshot of memory.

Measured 2026-12-19 against Asyncify (loop program, medians; S3 =
ESP32-S3 N16R8, XIP, 32 KB icache):

| | Asyncify (until 2026-12-20) | Wasm EH + split VM |
|---|---|---|
| `.wasm` | 230 KB | 120 KB |
| linear memory | 384 KB | 128 KB (32 KB stack) |
| x86-64 scan | 12.6 µs | 8.5 µs |
| i386 scan (software bounds checks, as on the S3) | 20.3 µs | 12.7 µs |
| S3 scan | 2,310 µs | 1,239 µs |
| S3, exception-heavy program | 39.8 ms | 10.7 ms |

What a Python build does for it: `-mexception-handling -mllvm
-wasm-enable-sjlj` (and `-mllvm -wasm-use-legacy-eh=false`, but for
`"exceptions": "legacy"`) on every translation unit; `mpy/eh/` first on the
include path (its `setjmp.h` shadows wasi-libc's); `wasm_eh_setjmp.c`
and `wasm_eh_sjlj.c`; the split `vm.c` (not in a debug build);
`embed_util.c` compiled with `-Dgc_collect=wasmplc_gc_collect_now`; a
32 KB wasm stack and `WASMPLC_PY_STACK_LIMIT` 24 KB; wasm-opt `-Os` with
exception handling (and reference types, for exnref) enabled and without
its memory-packing pass; the `wasmplc.requires` section for exnref; the hot
functions marked (§8a). The bridge's C is the same as it was under
Asyncify.

**The memory a controller gives it** (2026-12-21). The linear memory
above is what the module declares: two 64 KB pages. Every module is now
linked with `__heap_base` and `__data_end` exported
(`compile.rs`, `HEAP_BOUNDS_EXPORTS`), and WAMR gives one that never
grows its memory exactly `__heap_base` bytes instead (its shrunk-memory
rule): 80 KB with a 16 KB MicroPython heap, 110 KB with the default 48.
A module that does grow it - a debug build's snapshot, anything with
wasi-libc's malloc - has the two exports taken away again after
wasm-opt (`mod.rs`, `heap_bounds_for`): a runtime that asks WAMR for an
app heap gets it at an exported `__heap_base`, which is where malloc's
heap starts. And `-Os` runs without memory-packing, which split a
program's data into 164 segments around runs of zeros, to save the
zeros in the file; WAMR keeps about 40 bytes of RAM for each segment, so
one segment saves 6.5 KB on the controller for 457 bytes of file. Both
made a MicroPython program fit a Raspberry Pi Pico
(wasmplc-runtime-zephyr/spec/zephyr-controller.md §8c).

**The heap is set at deploy, not only at build** (2026-12-21). It is no
array: it starts at the linker's `__heap_base` and its size is a word in
the module's data, both read through an exported `wasmplc_py_heap`
(`py_tasks.rs`; `wasmplc-toolchain/modkit/src/py_heap.rs` reads and sets
them). The build moves the exported `__heap_base` global and the
memory's pages to the heap's end (`mod.rs`, `python_heap_end`). The
engineering server, staging a program to a controller that says its
pool (CAPS `program_memory_bytes_max`), takes the heap DOWN to what the
pool leaves and never up (`server/src/python_heap.rs`): the module
sent differs from the build in three numbers, and the stage's answer
says so (`python_heap`, finding `PYTHON_HEAP_FITTED`). So one build
runs everywhere: `--py-heap-kb` (48 KB unless said) is the most a
program gets. A Pico's two-core firmware leaves 45 KB, a one-core one
13 KB. Native code needs 30,736 bytes of the pool beyond linear memory
on a Pico, the same at a 16 KB and a 41 KB heap; the server keeps
32 KB. Measured there: the 48 KB build refused, set to 41 KB it ran
and matched V8 through deploys and a STOP/RUN. MicroPython's recursion
limit is the third word, set the same way to what the controller's
stack holds (`scan_stack_size`, `interp_stack_size`; spec/API.md).

Checked through the server's own build (stress, stress2, heavy,
recurse programs): state after 300-3,000 scans identical to the
Asyncify build on V8, WAMR AOT x86-64 and i386, except that recursion
stops at depth 217 instead of 26. Zero imports, 120 KB against 230 KB,
128 KB of memory against 384 KB. Interpreted on x86 it is 1.7 - 2.6×
faster. `wasmplc-build aot` compiles it with the fork's wamrc for
esp32s3, stm32f7_fpu and host.

On ARM (2026-12-20, STM32F746G Discovery, wasmplc-runtime-zephyr): a
Python program compiled for `stm32f7_fpu` runs its exceptions, at 3.0,
4.5 and 8.5 ms a scan for the bench's loop and two stress programs.
Interpreted (Zephyr builds WAMR's classic interpreter) they work but take
0.33 - 0.88 s a scan, so a Python program there needs an .aot.

The native stack for the recursion the limit allows (217 levels, about
128 KB) is there on both: the ESP32-S3's PSRAM boards give a 192 KB scan
stack, and so does the STM32F746G, in its SDRAM (wasmplc-runtime-zephyr,
`WASMPLC_SCAN_STACK`); such a program runs at 20 ms a scan there.
Interpreted, the F7's 64 KB interpreter stack is too small for it, which
matters little while interpreted Python is that slow on this part.

## 3. Scheduling - Python rides matiec's own tick

(With iecf it rides the glue's tick, found the same way - every TASK's
interval, Python's among them: `IECF.md`, "Python tasks". What follows
is matiec's.)

The glue's catch-up loop (`matiec_glue.c`, under `WASMPLC_HAS_PY`) runs

    config_run__(g_tick);      /* IEC tasks due this tick, first */
    wasmplc_py_tick(g_tick);    /* then any Python task whose divisor matches */
    g_tick++;

`wasmplc_py_tick` fires task i when `tick % divisor_i == 0` - the exact
gate matiec generates for its own tasks, on the same time base.
Consequences, all deliberate:

- Python tasks are declared to matiec as **programless TASKs**, so
  matiec's `common_ticktime` is the GCD of *every* declared interval,
  Python included. Any interval combination matiec accepts is
  schedulable - Python may be the fastest task, or the only one. The
  divisors are read back from matiec's own gating assignments
  (`matiec_tasks.gate_divisors`), with a build-time belt check that
  divisor x tick equals the declared interval;
- a **Python-only** project (no IEC instance left after partition) gets
  a generated reserved idle PROGRAM (`WASMPLC_PY_IDLE`, bound to the
  slowest Python task) because matiec's grammar wants at least one
  PROGRAM per RESOURCE. It is filtered from `wasmplc.tasks`, from task
  instrumentation and from the symbol table - no user surface shows it;
- a `.py` file with a `scan()` that **no instance schedules** is left
  OUT of the build, not refused. It has the same standing as an ST
  PROGRAM nothing instantiates, and it is a state the Workbench draws
  ("not scheduled"), so it cannot be allowed to break the project's
  build in between writing a task file and scheduling it. `wasmplc-build`
  warns by name and skips it. The warning matters: the other way to land
  here is a typo in the instance's `pou`, where the file you think is
  running never runs;
- a `.py` file with **no `scan()` at all** is not an unscheduled task,
  it is a LIBRARY (§11) - built, never scheduled, and never warned
  about;
- IEC programs run before Python within a tick;
- `wasmplc.tasks` metadata appends the Python entries after matiec's,
  with divisors that make `profile`'s due-computation and plctest's
  tick arithmetic correct with no special cases;
- `task_run(idx)` dispatches Python for `idx >= WASMPLC_PY_FIRST_INDEX`
  (generated `py_layout.h`), so `profile` times Python bodies too;
- the bridge maintains `wasmplc_current_task`, the ran-mask and the runs
  counter around each dispatch, so the scan watchdog names a hung
  Python task and TCO attributes its overruns - that machinery never
  learned Python exists, which is the design goal.

## 4. The `io` binding - reads and writes on the packed image

`generate_py_bridge` builds a table from the SAME `pi_symbols` pass
that writes `wasmplc.symbols`: one entry per located symbol whose LAST
path segment is unique across the process image (skips are reported as
a build warning). Entries carry offset, packed-BOOL bit, a type kind,
width, and writability (`input`-flagged symbols are read-only - the
driver owns them; writing one raises `TypeError`).

`io` is not a module: it is a const object of a custom type whose
`attr` slot handler scans the table - interned-qstr compare first (the
exact spelling costs no string walk), then a `strcasecmp` fallback:
the names are IEC identifiers and bind CASE-INSENSITIVELY (io.lamp ==
io.LAMP), because matiec canonicalizes identifiers uppercase and a
case-sensitive mirror of a case-insensitive namespace was a stumble
users hit immediately. Same rule for `retain.` (key case-collisions
are refused at build). It is injected into each task's globals dict,
so no import exists to get wrong.

Semantics are the host-write semantics of `wasmplc-core/spec/abi.md` §2a, applied at
task granularity: reads see the image as of the last completed scan's
copy-out (one scan stale for values the current scan is writing -
visible in the live-value badges, and correct: Python is a peer of the
drivers and the host, not a party to matiec's shadow); writes go
straight to the packed bytes, and ST's diff-based copy-out only writes
bytes the ST scan itself changed, so a Python-owned output survives the
ST scans between firings. Same thread, sequential within `scan()`: no
locks. Conversions: packed BOOLs by bit (retain BOOLs whole-byte, per
§6 of the ABI), ints sign/zero-extended by width, f32/f64; 64-bit
extraction uses `mp_obj_get_ll` (small ints AND mpz). No TIME, DATE/TOD/DT
or STRING: each is matiec's own struct (wasmplc-core/spec/abi.md §6), not a number, so
a Python task keeps a duration in a LINT.

## 5. RETAIN keys - state that migrates like any retained variable

`RETAIN = {"total": ("DINT", 5)}` is parsed with `ast` at build
(literal-only: migration needs a static layout, so a key created at
runtime cannot exist). Each key becomes a field APPENDED to `retain_t`
by `matiec_retain.generate_retain_bridge(extra_fields=...)` - the same
layout pass as the ST fields, with a `py<i>_` prefixed c_name (an ST
`VAR RETAIN` of the same name must not collide) and an instance-scoped
symbol path (`RES0.SUPER_INST.TOTAL`), retain-flagged.

That path+flag is the whole migration story: the scan engine's
`retain_migrate` matches by path+type and is language-blind, so a
Python key carries across an online change and a newly added key
cold-defaults, with zero scan engine changes.

Runtime access is WRITE-THROUGH on the region itself (the `retain`
object shares the `io` attr machinery with a different base pointer and
table). Two consequences:

- `retain_bridge.c`'s backup/restore deliberately EXCLUDE the Python
  fields - there is no matiec instance global to copy them from or to,
  and the region already holds the truth;
- cold defaults must be materialized somewhere, and that somewhere is
  `wasmplc_py_retain_cold_init()` (generated, plain C, no VM), called by
  the glue exactly when the retain magic is ABSENT - which is also the
  cold-init half of the scan engine's migration flow, so an ADDED key arrives
  at its declared default through the standard sequence (cold init,
  backup, overlay carried bytes, restore).

Keys share one `retain` namespace across a project's Python tasks
(build-validated unique).

## 6. VM lifecycle, faults, and the ring contract

`wasmplc_py_init` (from the glue's `init()`, after the image holds its
cold defaults) drives `py_init_body`: `mp_embed_init` on the fixed
heap (`--py-heap-kb`, default 48 - the GC pause bound is linear in it),
stack limit, qstr interning, then every LIBRARY module (§11) in the
build's order, then per task: a fresh globals dict, `io`/`retain`
injected, and the frozen `.mpy` loaded and executed with the `exec_mpy`
shape from MicroPython's embed port plus our fault handling.

Two landmines already hit, encoded here so they are not re-hit:

- **Module-level `STORE_NAME` writes through LOCALS**, which
  `fun_bc_call` does not switch (it switches globals only). Without the
  bridge's locals swap around the module-body call, every task's
  `def scan` lands in `__main__` and lookup fails with
  `KeyError: scan`.
- **The per-task dicts must be GC-reachable**: they are stored into
  `__main__`'s globals (a GC root) under the task name. A bare C static
  holding the only reference is NOT scanned by the collector, and the
  function object would be collected under it.

A module body that fails - an import that raised, a module-level
exception - is a program that can never execute a scan, so `init` TRAPS
after `wasmplc_py_init()` when the VM came out poisoned. That is what
makes the activation fail rather than the first scan: the scan engine's
`cmd_activate` refuses on a trapped init before it tears down the
outgoing program's I/O drivers (`cmd_reset` inherits the same gate), and
it reads the module's log ring for the reason, so the device log carries
the traceback exactly as it would for a scan-time fault. The simulator
does the same through `SimLoadError`.

Faults: the scan body runs under an `nlr` guard; an uncaught exception
calls `py_fault()`, which RESETS the module's log ring
(`wasmplc_hal_log_reset`) and prints the traceback into it - so the
whole ring is exactly that fault's report (and a 1 KB append-only
buffer cannot wedge full of stale text). The glue traps at the END of
`scan()`, after copy-out and the backups, so the last coherent state is
published first. the scan engine's FAULT transition then reads the ring
(optional `log_offset`/`log_len` exports, `wasmplc-core/spec/abi.md` §2): every line
into the device log under source `program`, and the ring's last line -
`RuntimeError: ...` - becomes `fault_reason`. `wasmplc_py_task_run`
traps when the body faulted, so `budget`/`profile` report the fault
(with the ring's exception line) instead of measuring a faulted no-op
as an ultra-fast success. Tracebacks carry file AND line
(`MICROPY_ENABLE_SOURCE_LINE`).

Recovery is the standard trap contract: stop + reset re-runs `init()`,
which rebuilds the VM from scratch.

## 7. The deploy-time budget check and Python

Nothing Python-specific in the mechanism (`wasmplc-runtime-linux/spec/scan-engine-protocol.md`
`budget`, `spec/API.md` §4) - which is the point - but two Python facts
matter when reading its numbers: the measured cost includes VM entry
and the task's logic but NOT a realistic GC pause (a fresh throwaway
instance's heap is nearly empty; the GC term is heap-linear and
analytic, `spec/languages.md` §2.1, and TCO enforces it at runtime);
and a task that traps at cold reports `trapped` with its exception
line, never a verdict.

## 8. The build, and the config coupling that bites

`wasmplc-build --py` per task file: `check_scan_contract` (ast), partition
out of the config BEFORE the CONFIGURATION is generated (matiec never
sees a Python task), `mpy-cross -s <name>` (the -s keeps the user's
filename in tracebacks; a syntax error fails the build), then one
zig `wasm32-wasi` compile of EVERYTHING - matiec output included - at
`-Os -g` (the name section must survive to wasm-opt, which finds the
hot functions by it, §8a), with wasm exceptions for setjmp/longjmp
(§2a), reactor exec model, a 32 KB linker stack (the C-stack budget
`WASMPLC_PY_STACK_LIMIT`, 24 KB, assumes it; under Asyncify it was
256 KB, §2), then `wasm-opt -Os` with exception handling enabled. A
project with no `--py`
never touches any of this and builds byte-identical to a toolchain
without it - pinned by test.

**The embed tree is coupled to the config.** `wasmplc-toolchain/wasmplc-build/mpy/
micropython_embed/` is generated (`make -C wasmplc-toolchain/wasmplc-build/mpy MPY_DIR=...`)
with `wasmplc-toolchain/wasmplc-build/mpy/mpconfigport.h` on the include path, and the
generated qstr tables and headers DEPEND on that config. Changing
`mpconfigport.h` (a ROM level, float impl, `MICROPY_ENABLE_SOURCE_LINE`)
requires REGENERATING the tree, or the build compiles a stale
configuration without complaint. The config's non-obvious choices:
compiler OUT + `MICROPY_PERSISTENT_CODE_LOAD` (bytecode arrives
frozen), float `DOUBLE` + `LONGINT_IMPL_MPZ` (REAL/LREAL, and the
64-bit integers - a LINT of microseconds for T#1h is past 31-bit small
ints), `MICROPY_NLR_SETJMP` (§2a) + `MICROPY_GCREGS_SETJMP` (which
with wasm exceptions spills nothing the collector can use; §2a's
collector rule is what makes the scan sound), `MICROPY_STACK_CHECK`
(the limit, 24 KB of the 32 KB stack, is about 217 levels of Python
recursion, and the check turns exceeding it into a catchable
RuntimeError instead of a raw out-of-bounds trap).

**How it runs, and a faster build.** `spec/languages.md` §4.1 measures
the two VMs (MicroPython's, inside WAMR's): WAMR fast interpreter
vs AOT vs V8 vs native MicroPython. It also records why the VM stays in wasm
rather than moving into the runtime: deploy Python as AOT. §4.2
describes a prototype prebuilt Python base. A Python-only program is
packed into it as data in about 20 ms, with no zig and no wasm-opt
(prototyped on Asyncify); it is not merged.

## 8a. Hot-code placement (2026-12-19)

An AOT program runs from flash through the controller's instruction
cache, 16 or 32 KB on an ESP32-S3. A Python program's hot code is the
VM's bytecode loop and a few helpers, about 19 KB, and where those
functions land in the program is chance. With a small cache that chance
decides the speed: on the bench S3 N16R8 the same loop program scanned
in 1.72 to 2.59 ms depending on the build, and in 1.74 - 1.76 ms with
its ten hottest functions placed together.

- **The build** (`wasm_eh_pass`) runs wasm-opt with `-g`, which keeps
  the name section. The code is byte-identical to a build without it.
  It looks up `hot_funcs::PY_HOT_FUNCTIONS` by name (`mp_execute_bytecode`,
  `mp_map_lookup`, `mp_binary_op`, `gc_alloc`, ...) and writes their
  defined-function indices to a custom section, `wasmplc.hot`
  (`427,150,...`). Then it drops the name section, as `-Os` did before.
  A debug build of ST alone gets no list.
- **The AOT step** (`aot_compile`) passes the list as
  `--hot-funcs=427,150,...` when the module carries the section and the
  wamrc names the option in its usage. Only the WasmPLC WAMR fork's wamrc
  does. The AOT file is an ordinary one: wamrc puts the functions in
  `.text.hot.`, which WAMR's AOT format already lays out as one block, so
  every runtime loads it. A stock wamrc gets no option and builds the
  program as before.
- **The list is by name** because indices differ between builds: the
  Asyncify build and the wasm-exceptions one put the same functions at
  different indices, and so can any change to the VM or the bridge.
- **The 32 KB icache** is the larger lever (a loop program 30% faster,
  an exception-heavy one 62%). It is the firmware's to set
  (`wasmplc-runtime-esp-idf/boards/n16r8.sdkconfig`), and with it the
  placement adds about 4%.

## 9. The editor half

`workbench/src/lib/editor/py-live.ts` decorates `io.<TAG>` /
`retain.<KEY>` references with the same badges and watch pipeline the
ST editor uses. Its resolution REPRODUCES §4/§5's runtime rules - no
retain/aux flag + unique last segment for `io`, retain-flagged for
`retain` (the `aux` flag is the region discriminator; M-area located
symbols have empty flags and ARE bindable) - so a reference the runtime
would `AttributeError` on never decorates. The subscription joins the
decoration paths explicitly: an io tag belongs to another POU's
instance, outside the instance-scoped maps.

**Module globals** are the other half of a Python file's live view, and
they work the opposite way round. They are not symbols and cannot be:
they live in the VM heap with no address and no declared type, so there
is nothing for the watch path - which decodes bytes at an offset out of
the process image - to subscribe to. `wasmplc_py_globals` enumerates them
as `file.py:name=repr` lines instead. Both hosts read it: the simulator
straight out of its own instance, a device through the scan engine's
`py_globals` op at 2 Hz (`PyGlobalsStore`), and only while a `.py` file
is actually on screen - the read runs guest `repr` code under the
runtime's process-image lock, so a scan can wait on it (12-33 µs on a Pi
4B under AOT; no measurable effect on scan max or overruns even at a
100 µs period).

Two consequences the editor states rather than assumes: these badges
cannot be watched, written or forced like the `io.` ones two lines away,
and the listing is capped at 4 kB. The cap is what bounds the read - one
`history = [...10k items]` would otherwise make it unbounded - and the
module stops mid-listing when it hits it, so the final line is a partial
repr that the host drops before anyone sees it (a half-printed value
badged as a value is a lie). `truncated` then says names are missing.

## 10. Statement-level stepping (--py-debug, spec/debugging.md 2b)

A debug build compiles the VM's settrace hooks in
(`MICROPY_PY_SYS_SETTRACE`, `wasmplc-toolchain/wasmplc-build/mpy/debug/` - its OWN generated
embed tree, because the qstr tables depend on the config) and the
bridge grows a trace hook plus four exports. Where it may RUN is
policy, not mechanism: the simulator always, a device only in
maintenance posture (spec/debugging.md tier 4 - a production-posture
scan engine refuses the artifact at load). The mechanism, layer by layer:

- **Trace hook** (`trace_cb`, installed from C via `mp_prof_settrace`
  at the END of `wasmplc_py_init` - module bodies run untraced). Frozen
  bytecode traces: the mpy LOAD path runs `mp_emit_glue_assign_bytecode`
  which extracts the settrace prelude, and the source file resolves the
  way tracebacks do (`context->constants.qstr_table[0]`). Frame depth
  walks `code_state->prev_state` - upstream never populates
  `frame->back`.
- **Control block** (`wasmplc_dbg.h`, host-writable linear memory at
  `wasmplc_dbg_ctl_offset`): breakpoint table (file index into PY_TASKS,
  then the libraries, + line), one-shot step mode (line / over / out,
  judged by depth against `step_depth`), and the paused position (file,
  line, depth, the task's index of `wasmplc.tasks`) the module writes
  back. It is the module's one block: a glue whose own statements stop
  too uses it, its files after Python's (`wasmplc-toolchain/wasmplc-build/IECF.md`, "ST
  breakpoints").
- **STOP** (`mpy/eh/wasm_eh_setjmp.c`, §10a): a hit calls
  `wasmplc_pause()`, which longjmps out of the run to the drive; the
  module stands stopped mid-tick, its memory as the stop left it.
  `wasmplc_dbg_resume` restores the snapshot taken when the run began
  and replays the run up to the statement that stopped, then goes on.
  (Until 2026-12-20 this was an Asyncify unwind that parked the VM's C
  stack in a buffer and rewound into it, §2.)
  A task run by `task_run` (a `profile`, wasmplc-core/spec/abi.md §3) does not stop:
  `wasmplc_py_task_run` runs the body with the hook quiet, because
  nothing would resume it there and a run cut short at a breakpoint
  would be timed as if it were the task.
  The stop keeps its own entry pointer - other drives (the globals
  enum) run while it stands and must not replace it.
- **GC soundness**: no collection runs while a stop stands. `gc_lock()`
  is taken before the stop, and the run's drive depth is left raised,
  so the objects the host lists stay where they are; an enum that
  exhausts the heap raises MemoryError (caught, truncated listing)
  instead of corrupting. The resume's restore undoes both.
- **Tick accounting** (bridge + glue `WASMPLC_PY_DEBUG` blocks): a pause
  leaves the tick unfinished - glue keeps `g_tick` AND the accumulated
  time, and scan() is a no-op while the stop stands (time does not
  accrue). The resume completes the stopped body, runs the tick's remaining
  Python tasks, and flags the tick done; the next scan() consumes the
  flag and advances past it. The pipeline test's blink strip is the
  proof this arithmetic is exact.
- **The resume is the glue's export** (`wasmplc_dbg_resume`), and the
  bridge's half is `wasmplc_py_dbg_resume`, which it calls: the glue
  knows what else the tick has. At a stop it copies the retain and aux
  regions out, so the host reads what the IEC tasks of the tick left
  (`wasmplc-core/spec/abi.md` §2b). matiec's glue copies the image out when the
  resume has finished the tick, and not at the stop
  (`wasmplc-toolchain/wasmplc-build/MATIEC.md` §9.2); iecf's has the image in place, and runs
  the tick's Python tasks after a stop in ST (`wasmplc-toolchain/wasmplc-build/IECF.md`).
- **Frame visibility**: module globals only (`wasmplc_dbg_enum`,
  name=repr lines) - MicroPython compiles local names away, the
  documented v1 limitation. The stack-top landmine this work found:
  `mp_cstack_usage` is an UNSIGNED subtraction, and the recorded top
  (previously py_init_body's frame) sat 16 bytes below where
  py_scan_body can run - production survived by luck, debug flipped the
  sign into "maximum recursion depth exceeded" on the first call. The
  top now comes from wasmplc_py_init's frame, above every scan-path
  body.

A production build carries none of this (`test_debug_flag_off_carries_
no_debug_exports` pins it).


## 10a. The debugger by replay (every debug build, since 2026-12-20)

Every debug build stops by REPLAY (`mpy/eh/wasm_eh_setjmp.c`), with or
without Python: a debug build of ST alone links the same file without
MicroPython (`src/build/compilers.rs`, "The pause"). It replaced
Asyncify's pause, which unwound the run into a buffer and resumed by
rewinding into it (§2); it was a prototype behind `--wasm-eh` from
2026-12-19. Its C calls are `wasmplc_pause`, `wasmplc_paused` and
`wasmplc_resume` (the last two `wasmplc_asyncify_*` until 2026-12-20),
and every host drives it through the same exports as before:

- **A run** is a drive at depth 0: a Python task's body, or the IEC half
  of a tick in an iecf build. When a stop is possible in it (a
  breakpoint set or a step armed), the drive first copies the program's
  memory above the stack (empty between runs) into pages grown above
  everything else. Each statement that could stop counts itself.
- **A stop** records its count and `longjmp`s out of the run: through
  every MicroPython catch (each takes only its own jumps) to the drive,
  with the stack pointer put back by LLVM. Memory stays as the stop left
  it, which is what the host reads: position, globals, the image.
- **A resume** copies the snapshot back, except what is registered as
  kept (the control block, the log ring, the tick's bookkeeping in the
  bridge and the glue), and runs the same entry again: up to the counted
  statement it neither stops nor prints, then it is the run and may stop
  again.

Why a run comes out the same each time: a program has no imports. All
it reads is its memory, which is restored, and the scan's argument,
which is the same; the runtimes copy inputs in before a scan and never
during one (the Linux engine holds `g_pi_lock` across the scan). The
driver checks it: every replay must reach the statement it stopped at
(`wasmplc_replay_stats`, "diverged").

What it costs: the snapshot's pages (a Python program's 96 KB above the
32 KB stack: 128 KB → 256 KB of memory while debugging), a copy at the
start of each run while a breakpoint is set, and on each resume a copy
back plus the run again up to the stop (0.5 ms here for the mixed test
program, restore and the rest of the tick included). The debug build is
the release build plus settrace, without the VM split.

Verified: `tests/py_debug.rs` and `tests/iecf_both_debug.rs` - the
scenarios written for the Asyncify debugger, in V8 (the simulator's
engine) and on the Linux scan engine built on the WAMR fork with the classic interpreter and its exceptions
(`WASMPLC_TEST_SCAN_ENGINE`): breakpoints, steps line/over/out, a step
from ST into Python and from Python into the next tick's ST, exact tick
arithmetic across stops, a fault after stops, draining a stopped module,
the `release` pause policy. The replay counters confirm every resume was
a replay and none diverged.

Not yet: a device check on the ESP32. Possible because of it and not
with Asyncify: stepping BACK, a replay to the statement before.

## 11. Library files - a `.py` with no `scan()`

The discriminator is the file's own content (spec/libraries.md §1):
`declares_scan` at build time, no metadata and no naming convention. A
file WITHOUT a top-level `scan()` is a module the task files import:

    # scale.py - a library
    def to_celsius(raw):
        return raw * 0.1 - 273.15

    # main.py - a task
    import scale
    def scan():
        io.temp_c = scale.to_celsius(io.temp_raw)

How it works, and the two things that make it work at all:

- **`sys.modules` is the whole mechanism.** A library becomes a real
  module object (`mp_obj_new_module`, which registers it in the loaded-
  modules dict) whose globals the frozen body executes into. There is no
  filesystem inside the wasm module and no import path to configure, so
  a module that is not registered is not importable - `import scale`
  would raise `ImportError: module not found`, which is exactly what it
  did before this existed. Task modules keep their old shape (a private
  dict under the task name in `__main__`) and are NOT importable: a task
  is not a library.
- **Order is decided at build time** (`order_libraries`): the libraries
  are topologically sorted by the imports `ast` finds in them, and a
  cycle is a build error naming both files. Their bodies all run before
  any task body, so a task's `import` never depends on task order. A
  relative import is refused - a project is a flat set of files.
- **An import that resolves to nothing is refused at build**
  (`check_imports`), by file and line, because the alternative is an
  ImportError at VM init - i.e. a FAULT on the first scan of a deployed
  program. What the VM can actually import besides the project's files is
  read from the embed tree's `genhdr/moduledefs.h`: with today's
  `mpconfigport.h` that is `builtins` and `gc`, so `import math` and
  `import time` are build errors, not runtime surprises. Enabling a
  module in the port makes it importable with no change here, which is
  why the list is read rather than hardcoded.

What a library gets: `io`, because that is the device's process image
rather than one task's. What it does not: `retain`, because a retained
key is instance-scoped (`RES0.<INSTANCE>.<KEY>`) and a library
has no instance - both a `RETAIN` declaration and a bare `retain.`
reference are refused at build, by file and line.

A failure in a library body is a load failure the same way a task
module's is - and a load failure REFUSES THE ACTIVATION (§6): the
traceback names the library file and line, and the program that was
running keeps running.

A library nothing imports is built in anyway and warned about by name.

Library module globals are listed by `wasmplc_py_globals` like a task's,
keyed by their own file name, so their live values appear in the
editor. Debug builds (`--py-debug`) give library files breakpoint
indices too, after the tasks' - and because the scan engine's table is 16
files, a debug build with more than 16 `.py` files is refused rather
than silently truncated.
