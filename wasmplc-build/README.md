# toolchain/ - compilation pipeline glue

The matiec→wasm pipeline: located-variable accessor generation binding
compiled logic to the process-image layout, the zig cc wasm32 invocation,
custom-section injection (`wasmplc.identity` / `wasmplc.symbols`), and an
optional `wamrc` AOT step. **Real matiec integration is wired in and
verified** - see "The matiec spike" below - it's just never *installed*
by anything in this repo, on purpose.

This file documents *our* pipeline. For a reference on how matiec itself
actually works internally - the accessor macros, the X-macro tricks, the
file formats, the naming conventions `matiec_glue.c`/`src/matiec_retain.rs`/
`src/matiec_symbols.rs` depend on - see **[`MATIEC.md`](MATIEC.md)**. For the
Python soft-task internals - setjmp/longjmp as wasm exceptions, the tick
dispatch, the binding tables, the RETAIN write-through, the fault ring -
see **[`PYTHON.md`](PYTHON.md)**; read it before touching
`src/py_tasks.rs`, the glue's `WASMPLC_HAS_PY` blocks, or `wasmplc-toolchain/wasmplc-build/mpy/`.
For the AOT step - what `wamrc` is, which CPUs it compiles for, why
Xtensa needs WasmPLC's LLVM, and how to give a server one (a Pi
included) - see **[`WAMRC.md`](WAMRC.md)**.

## The command, and its tests

The toolchain is the Rust crate `wasmplc-toolchain` here, a member of this
repository's cargo workspace: `cargo build --release` at the repository's
top makes `target/release/wasmplc-build` (what the server runs, with the
subcommands `st`, `spec`, `aot`, `aot-targets`, `toolchain` and
`configuration`, below) and `wasmplc-compare`. `src/` is one file per part (`src/build/` is the
command itself); the module kit it builds with is wasmplc-core's
`modkit/` crate, beside this repository. It was Python until 2026-12-17
(`build.py` and the modules it imported); the Rust writes the same bytes.

    cargo test -p wasmplc-toolchain                    # every test
    cargo test -p wasmplc-toolchain --test pipeline    # one file of tests/

The tests build real modules, so they need the pinned zig (below), and
run on each IEC compiler installed (`WASMPLC_IECF_BIN`,
`WASMPLC_MATIEC_DIR`; a test skips, saying so, without one) and on the
real scan engine (`wasmplc-runtime-linux/build.sh`). `plctest.py`, the
Python harness for testing PLC programs (below), is the one Python left
here; `tests/test_plctest.py` tests it (pytest).

## What happens to a project: `wasmplc-build st`, step by step

`wasmplc-build` is WasmPLC's compiler driver: it turns a project into the
`.wasm` program a controller runs. The server ships it as
`/usr/lib/wasmplc/server/bin/wasmplc-build` and runs it in a sandbox
(bubblewrap) for every Build or Deploy in the Workbench; on a bench it is
run by hand.

```
ST source ──► IEC compiler ──► C ──► zig's clang ──► .wasm ──► wamrc ──► .aot
             iecf (default)         wasm32, every                 (optional:
             or matiec              C file at once                --aot)
```

1. **The IEC compiler** - iecf (IEC 61131-3 Edition 3), or matiec with
   `--compiler matiec` - compiles the ST source to C. Every language a
   project is written in reaches it as one ST text (below, "Five
   languages, one backend").
2. **What is around the program** is generated from the project: the
   task model and the CONFIGURATION (`--config`, `wasmplc.json`), the
   I/O mapping (`--io-map`, `io_map.json`), the global variables
   (`--globals`, `globals.gvl`), and Python tasks (`--py`), which run on
   MicroPython.
3. **C to WebAssembly**: zig's clang compiles every C file for `wasm32`,
   in parallel, and links them into one module that follows the ABI
   (`wasmplc-core/spec/abi.md`), so every runtime loads it the same way.
4. **Custom sections** go into the `.wasm`: the symbol table (each
   variable's name and place), retained variables, the tasks, the
   capabilities. The Workbench's Watch tab and the runtimes read them.
   Both compilers end at this same step, so nothing after it can tell
   which one built the program.
5. **Ahead of time**, with `--aot --aot-target <device>`: `wamrc` compiles
   the `.wasm` to the controller's own machine code, which runs faster
   than the interpreter (`WAMRC.md`).

Its commands:

| Command | What it does |
|---|---|
| `st SOURCE.st -o OUT.wasm` | The build above. Flags for the compiler, I/O map, globals, configuration, name, version, Python tasks and AOT; `wasmplc-build st -h` lists them. |
| `spec SPEC.json LOGIC.c -o OUT.wasm` | The stand-in from before matiec was wired in: C written by hand in matiec's shape, with a JSON variable spec. Works with no IEC compiler installed. |
| `aot IN.wasm -o OUT.aot --aot-target T` | The ahead-of-time step alone, for a `.wasm` already built. |
| `aot-targets` | The AOT targets as JSON - `host`, `esp32s3`, `stm32f7_fpu` and `stm32f7_vfp` for an STM32F7 with its FPU, and `rp2040` for the Raspberry Pi Pico - with each one's `wamrc` flags. |
| `toolchain` | The IEC compiler set up, its version and what it can do, as JSON. The server shows it in the Workbench. |
| `configuration` | The CONFIGURATION a build would generate from `wasmplc.json` and `io_map.json`, without building. |

For example, on a bench, a blinker for an STM32F7 with its FPU:

    wasmplc-build st blink.st -o blink.wasm --io-map io_map.json
    wasmplc-build aot blink.wasm -o blink.aot --aot-target stm32f7_fpu

## The same source, the same bytes

A program's `.wasm` depends on its source and on the versions of the tools,
and on nothing of the machine: not the folder, the user, the kept objects
or how many files compile at once. The `.aot` of each target likewise.
One thing is left, `built` in `wasmplc.identity`, the time of the build;
`SOURCE_DATE_EPOCH` (seconds since 1970) gives it. So anybody can check a
program: build its source with the `built` it carries, and compare.
`tests/reproducible.rs` holds it, on whole files, for ST, I/O, a debug
build and Python tasks, and for the `.aot` of three controllers. The build
in the browser gives the same bytes too (wasmplc-toolchain's
`test/program.mjs`).

## Which compiler

`wasmplc-build st` takes the IEC compiler from `--compiler`, else
`WASMPLC_COMPILER` (the server's `[toolchain] compiler`), else iecf;
the server itself always says which, iecf unless its settings say otherwise. The
choice is one seam in `wasmplc-build`: what makes a project one IEC text
before it, and what compiles C to wasm32 and writes the module's sections
after it, are shared; between them a compiler's own class turns that text
into C, symbols and tasks. `Matiec` is everything this file and
`MATIEC.md` describe. `Iecf` - [iecf](https://github.com/wasmplc/iecf),
WasmPLC's own compiler - is `IECF.md`: its binary (`--iecf-bin`,
`WASMPLC_IECF_BIN`, or `iecf` on the PATH), `src/iecf_module.rs` and
`iecf_glue.c`. Both build to the same ABI; Python tasks and SFC manual
mode are matiec's only, for now (`wasmplc-core/spec/abi-revision.md` §11).

## matiec is real, working, and deliberately not here

matiec is a genuine, mature open-source IEC 61131-3 compiler (GPLv3;
`beremiz/matiec` upstream). It builds cleanly with a standard autotools
toolchain (`autoreconf -i && ./configure && make`, needs bison/flex/g++)
and produces `iec2c`, a real ST → C compiler. None of that is hard. What's
deliberate is that **it doesn't live in this repository, or even nested
inside it** - not gitignored-and-nested (contrast `wasmplc-runtime-linux`'s
WAMR checkout, which is exactly that, because WAMR is Apache-2.0 and has
no boundary to protect), but a genuinely separate checkout outside this
working tree entirely. `ARCHITECTURE.md` §10/§11 requires the GPLv3
boundary stay "physically visible," and `CONTRIBUTING.md` bans copying
matiec code in; a sibling clone, invoked as an external binary at build
time, is what makes that real rather than aspirational (§11's mechanism:
matiec is a "separately-invoked tool whose output is not captured" - GPL
doesn't propagate to compiler *output*, but only if the source truly
isn't bundled).

So: `wasmplc-build st` takes `--matiec-bin`/`--matiec-lib` (or
`$WASMPLC_MATIEC_DIR` - or the explicit
`$WASMPLC_MATIEC_BIN`/`$WASMPLC_MATIEC_LIB` pair) pointing at *your own* matiec
checkout+build, wherever you put it. Nothing here clones or builds matiec
for you, and CI's `toolchain-test` job skips the matiec-dependent test
when those env vars aren't set (they never will be on an ordinary
runner) - see `tests/support/mod.rs`.

## The pipeline, two ways in

```
                  ┌─ gen_layout.rs ─┐        (no matiec: hand-written JSON spec
   VARS.json ─────┘                 │         is the single source of truth)
                                     ▼
                          process_image.h/.c,
                          identity.json, symbols.json
                                     │
   LOGIC.c(s) ────────────────────┐ │
   (hand-written, shaped          │ │
    like matiec output)           │ │
                                   ▼ ▼
                         zig cc --target=wasm32 ──▶ plain .wasm
                                                          │
        ── OR ──                          wasm_sections.rs┤
                                                           ▼
   SOURCE.st ──▶ iec2c (real matiec,          wasmplc.identity +
                 external, yours) ──▶              wasmplc.symbols
                    │                              injected
                    ▼                                     │
          Config*.c, Res*.c, POUS.c/h,      wamrc (optional, if on PATH)
          LOCATED_VARIABLES.h, VARIABLES.csv               ▼
                    │                                 .wasm / .aot
                    ▼
          matiec_glue.c + matiec_symbols.rs
          (static glue + symbol extraction,
           not per-project generated)
```

(`gen_layout.rs` and `wasm_sections.rs` are the module kit's,
`wasmplc-toolchain/modkit/src/`; the rest is this folder's `src/`.)

**`modkit/src/gen_layout.rs`** - the no-matiec path's generator. A JSON spec (see
`examples/demo_mixer.vars.json`) is the single source of truth for every
variable: path, IEC type, C field name, flags. Computes byte offsets once
with the same natural-alignment rule a C compiler applies (wasmplc-core/spec/abi.md
§6 - all these types have `align == size`), emitting *both* the C
struct/header the logic links against *and* the `wasmplc.symbols` JSON -
closing the exact bug shape the Python server's `scripts/build_demo_module.py` had
before this existed: hand-copied offsets that could silently drift from
the actual struct.

**`matiec_glue.c`** - the real-matiec path's counterpart. Not generated
per-project: it's a fixed file that pulls in *whatever project's*
`LOCATED_VARIABLES.h` is on the include path (matiec emits this - one
`__LOCATED_VAR(type, name, io_class, ...)` line per `AT %...` variable)
through the same two-pass X-macro trick matiec's own reference host
(`matiec/tests/plc.c`) uses, except targeting struct fields instead of
independent globals - so WasmPLC's ABI (one contiguous, offset-addressable
process image) holds instead of matiec's default "every located variable
is its own global" layout. Also provides the four required ABI exports
and calls matiec's `config_init__()`/`config_run__(tick)` from WasmPLC's
`init()`/`scan(dt_us)`.

**`src/matiec_symbols.rs`** - parses matiec's own `LOCATED_VARIABLES.h` (types
+ I/O class) and `VARIABLES.csv` (friendly dotted paths, positionally
paired - matiec doesn't cross-reference the two itself) into a symbol
table, reusing `modkit/src/gen_layout.rs`'s exact layout algorithm so the offsets it
computes are guaranteed to match what `matiec_glue.c`'s struct actually
contains.

**`modkit/src/wasm_sections.rs`** - appends the two custom sections to a compiled
module. One implementation, shared by both paths and, on the Python
server, by its `scripts/build_demo_module.py`.

## Five languages, one backend - the build stage by stage

Every implemented language converges on matiec, and **only the front-end
differs**. From `iec2c` onward the pipeline is identical, which is why
the module that comes out of a ladder diagram is indistinguishable from
one that came out of hand-written ST.

```
ST  ──────────────────────────────┐
IL  ──────────────────────────────┤
SFC ─→ textual SFC (matiec's own) ─┤→ iec2c → C → bridges → zig cc wasm32 → sections
FBD ─→ plain ST (calls + assigns) ─┤
LD  ─→ plain ST (same generator)  ─┘
PY  ─→ mpy-cross bytecode + the MicroPython VM, compiled INTO the same
       module beside the matiec output (see "Python tasks" below) -
       the one front-end that adds sources to the C stage instead of
       text to the matiec stage
```

### The front-ends

**ST** - the reference path; the source goes straight to matiec.

**IL** - the identical path, with no special-casing anywhere.
`matiec_glue.c` operates on matiec's *output* C (`POUS.c`, `Config*.c`,
`LOCATED_VARIABLES.h`) and never on its input syntax, so nothing in this
toolchain is ST-specific. Pinned by `test_other_iec_language_il`.

**SFC** - the odd one, and in a good way. matiec parses textual SFC
natively (`INITIAL_STEP` / `STEP` / `TRANSITION` / `ACTION`), so
`sfc-generate.ts` is a **transcription** of the chart rather than a
compilation of it - sequencing semantics stay matiec's problem. This is
where the `TRANSITION (PRIORITY := n)` landmine lives: no space after
the paren, or `iec2c` hangs on a divergence
(spec/graphical-languages.md).

**FBD** - matiec has no FBD front-end at all, so here the generator *is*
the compiler: two graphs (a value graph of inlined operators, where a
cycle is an error; a sink graph of FB calls, where a cycle is legal
feedback through state), topologically sorted with position only
breaking ties. Every block emits as a **call** - `AND(a, b)`, which is
legal ST - so operator precedence never arises.

**LD** - not a separate phase. Three controller kinds (`rail`, `contact`,
`coil`) on the *same* document, validator and generator as FBD. The one
added shape: a rung branch is a wired OR, so ladder elements take a
*list* of sources where an FBD pin takes one.

Graphical documents become `<file>.st` via `buildPayload()` - in the
browser, or headlessly via `src/graphical.rs` (see below).

### Refused before anything is compiled

`src/loop_check.rs` runs first, so a refusal costs no matiec invocation and
reads as the first thing wrong rather than the fourth: **a loop whose end
is not statically known does not compile** (spec/languages.md §8.2).
`WHILE`/`REPEAT` in ST, a backward `JMP` in IL, refused; `while` and
recursion in Python, warned, because a soft task has a budget check and a
recoverable fault path. `FOR` is never reported - IEC evaluates its limit
once at entry, so it terminates.

Two things about where this runs, both deliberate:

- **The build service checks in its ROUTER, before concatenating.**
  The server (`server/src/builds.rs`) joins a project's ST into one `project.st`
  for iec2c, so a refusal raised down here would say `project.st:214` - a
  line nobody can act on. Up there each file still knows its own name.
  `wasmplc-build` checks too, for the CLI and `plctest` path where the file it
  is handed IS the user's.
- **The opt-out is `"strict_loops": false` in `wasmplc.json`**, not a
  flag: a decision that travels with the project rather than one the next
  person cannot see (spec/projects.md §1).

matiec needs no help with recursion, verified rather than assumed: a
function calling itself is rejected because inside a FUNCTION the name is
the return variable, and mutual recursion needs a forward reference,
which single-pass declaration-before-use refuses. Python is where
recursion is both possible and dangerous, so its call graph is checked.

### Shared source assembly, before matiec

Applies to every language above, in this order:

1. **CONFIGURATION** generated from `wasmplc.json` and appended *after*
   the POUs - matiec is single-pass and the block references POU types
   declared above it (`src/task_config.rs`, spec/task-config.md).
2. **`io_map.json`** splices `VAR_GLOBAL` channel declarations into the
   CONFIGURATION and `VAR_EXTERNAL` blocks into each POU. Spliced
   *inline*, adding no lines, so matiec's `file:line:` diagnostics still
   point at the user's own source (`src/project_io.rs`, spec/io-tags.md).

### Shared backend, after matiec

1. `iec2c` → C.
2. `check_unique_locations` - iec2c exits 0 on duplicate located
   addresses; caught here with a real message instead of a strange
   failure two stages later.
3. Four generated bridges, all unconditional:
   **retain** (`src/matiec_retain.rs` - per-variable, not matiec's wholesale
   `-O b`), **task** (`src/matiec_tasks.rs` - the `task_run` export plus
   task metadata), **aux** (`src/matiec_aux.rs` - non-located, non-retained
   variables: POU locals and FB interface members like a TON's `ET`/`Q`),
   and **SFC** (manual-mode exports; step count 0 when there is no chart,
   which is how scan engine feature-detects).
4. `extract_symbols` → `packed_layout` → `pi_layout.h`. This runs
   **before** the C compile since wasmplc-1: that one algorithm decides
   the bit-packed image shape, and the glue needs its sizes to build the
   PI array.
5. `zig cc --target=wasm32-freestanding`: `matiec_glue.c` + the four bridges +
   `Config*.c`/`Res*.c` - **not** `POUS.c`, which matiec `#include`s
   inline (that is why its functions are `static`; compiling it again
   standalone is wrong, not merely redundant).
6. Custom sections appended by `modkit/src/wasm_sections.rs`: `wasmplc.identity`,
   `wasmplc.symbols`, always; `wasmplc.tasks` and `wasmplc.io` only when
   the project has them - absent, never empty.
7. `--aot` optionally runs `wamrc`.

The glue's load-bearing detail: `scan(dt_us)` accumulates real elapsed
time and calls `config_run__()` only once a full `common_ticktime__` has
passed, possibly several times to catch up. Calling it once per scan
silently mis-times every task whenever the scan period differs from the
fastest task's - see the multi-task section below.

### The one non-language path

`wasmplc-build spec` takes a hand-written JSON variable spec plus C logic and
never involves matiec. It is the phase-0 benchmark path and stays
**wasmplc-0** (unpacked process image) while the matiec path is
**wasmplc-1** (bit-packed, with `%IX`/`%IB`/`%IW` aliasing). Runtimes
accept both; each module self-describes its layout.

**Not implemented:** Rust (roadmap, the first non-IEC language), Go
(deliberately skipped). Python IS implemented (below): build path,
process-image bindings, RETAIN key API and Workbench surface
(spec/languages.md §4).

## The compilers in WebAssembly - the files the browser runs

One toolchain everywhere (florin, 2026-12-23): the browser builds programs
with zig's clang, iecf, mpy-cross, wasm-opt and wamrc built to WebAssembly
(the wasmplc-toolchain repository), and a server can run the same
files, in Wasmtime. Nothing in this crate knows of it: `bin/zig`,
`bin/iecf`, `bin/mpy-cross` and `bin/wasm-opt` beside `wasmplc-build` are
then links to `wasmplc-wasm-tool`, which runs the file of that name in
`wasm/` next to `bin/` (`wasm-tool/src/named.rs`). Each run is a process of
its own, in the build's sandbox. The package takes them with `WASM_TOOLS=`
(`packaging/build-deb.sh`). The native tools work as before.

The browser comes first (florin, 2026-12-24): the Workbench asks the server
what it would run (`POST /build/prepared`) and runs it on the user's
computer, and the server builds only when that does not work. Native code
for a controller reached through a server is that server's to compile (spec/API.md; `workbench/src/lib/toolchain-build/`). A flag added to
a wamrc call therefore belongs in this crate, where both take it from:
`server/src/native_code.rs` runs wamrc itself and must run it alike.

`cc.wasm` is the part of zig the builds here use, one ready command for
each way they call `zig cc`. **A new flag on a `zig cc` call needs a new
profile there** (its `clang/gen-cc.mjs`): it refuses a call it does not
know, by name.

## Python tasks - `--py` (spec/languages.md §4)

This section is the user contract; [`PYTHON.md`](PYTHON.md) is the
internals reference, one layer down.

A Python task is an ordinary task in the project's structured config
whose instance `pou` names a `.py` file (by stem). The file defines
`def scan():`, called once per task interval; `io` is predefined in its
namespace and binds every located tag with an unambiguous name -
`io.START_BUTTON` reads, `io.PUMP_RUN = True` writes, writing an input
raises. Reads see the process image as of the last completed scan's
copy-out and writes behave exactly like host writes (wasmplc-core/spec/abi.md §2a's
coexistence rules), so a Python-owned output survives the ST scans
between task firings. An uncaught exception FAULTs the program with the
traceback in the module's log ring, recoverable by stop+reset.

```bash
wasmplc-build st examples/demo_py.st -o /tmp/demo.wasm \
    --matiec-bin ... --matiec-lib ... \
    --config examples/demo_py.wasmplc.json --py examples/demo_py_super.py
```

**Retained Python state** is a literal dict at the file's top level:

```python
RETAIN = {"total": ("DINT", 5), "high_water": "REAL"}   # (type, default) or type

def scan():
    retain.total = retain.total + 1
```

Each key becomes a field in the SAME retain region the ST `VAR RETAIN`
fields occupy (appended by the same layout pass, instance-scoped
symbol path), so it survives an online program change by the ordinary
path+type migration, a newly added key arrives at its declared cold
default, and the Watch tab lists it like any retained variable. The
declaration is literal-only and parsed at build time with `ast`,
because migration needs a static layout - a key created at runtime
could not survive an online change, so it cannot exist. Keys share one
`retain` namespace across a project's Python tasks. Reads and writes
are write-through on the region itself; the values also ride whatever
lands for power-cycle persistence (TODO.md - the standing gap, shared
with ST).

The build freezes the file with mpy-cross (a syntax error fails the
build, not the device), generates `py_bridge.c` (VM init, per-task scan
bodies entered through `wasmplc_drive`, PYTHON.md §2a - the watchdog/attribution
markers, fault-to-trap) plus the `io` binding table from the same
symbol pass that writes `wasmplc.symbols`, compiles everything -
matiec's output included - with zig's wasm32-wasi target and
MicroPython's setjmp/longjmp as wasm exceptions, and optimizes the whole
program with Binaryen's wasm-opt. Python rides matiec's own
tick: its tasks are declared to matiec as programless TASKs, so the
common tick is the GCD of every declared interval and any combination
is schedulable - Python may be the fastest task, or the only one (a
Python-only project gets a generated, invisible idle PROGRAM because
matiec's grammar wants one). Python metadata lands in `wasmplc.tasks`
after the IEC tasks', `profile`/`task_run` dispatch it like any task,
and the watchdog names it when it hangs. The ST path has no setjmp in
it, so the hard-RT ST path costs the same as in a pure ST module -
measured in `wasmplc-server/benchmarks/python_mixed/` (then with
Asyncify, which instrumented only the MicroPython side). A project with
no `--py` builds byte-identical to a toolchain without any of this.

One-time setup (matiec-pattern externals, none vendored):

```bash
git clone https://github.com/micropython/micropython && cd micropython
git checkout 06bcfd5 && make -C mpy-cross          # the bytecode freezer
cd <wasmplc> && make -C wasmplc-toolchain/wasmplc-build/mpy MPY_DIR=/path/to/micropython
                                                   # the embed C tree, generated
                                                   # with wasmplc-toolchain/wasmplc-build/mpy's config
pip install ziglang==0.17.1                         # wasm32-wasi compiler: zig at the pin
                                                   # (or WASMPLC_ZIG naming a zig 0.17.1)
npm install binaryen                               # wasm-opt
```

Then `WASMPLC_MPY_DIR=/path/to/micropython` (or `WASMPLC_MPY_CROSS`
directly), optionally `WASMPLC_MPY_EMBED_DIR` (defaults to
`wasmplc-toolchain/wasmplc-build/mpy/micropython_embed`) and `WASMPLC_WASM_OPT` (defaults to
`wasm-opt` on PATH). Without them, a build with `--py` fails with the
setup instructions; everything else is untouched. `--py-heap-kb`
(default 48) sizes the VM heap - the GC pause bound is linear in it
(spec/languages.md §2.1).

setjmp/longjmp - how Python's VM raises its exceptions - are built as
wasm exceptions (PYTHON.md §2a). Only a controller whose WAMR has wasm
exception handling runs the program: the WasmPLC WAMR fork from tag
`WAMR-2.4.6-wasmplc.6` (any other refuses it at load). Until 2026-12-20
they were built with Binaryen's Asyncify, and wasm exceptions were the
`--wasm-eh` option; against Asyncify a program is half the size, needs a
32 KB wasm stack instead of 256 KB and scans faster, so Asyncify was
dropped and the option with it.

`--py-debug` builds the statement-level stepping variant
(spec/debugging.md 2b): the VM's settrace hooks compiled in, breakpoint/
step/pause exports. A stop is a longjmp out of the run, and a resume
replays the run from a snapshot of memory up to the stop (PYTHON.md
§10a). It runs in the simulator, and on a device only in
maintenance posture (tier 4 - the runtime refuses it otherwise). It
needs its OWN embed tree - the
qstr tables depend on the config - generated once with
`make -C wasmplc-toolchain/wasmplc-build/mpy/debug MPY_DIR=/path/to/micropython`
(`WASMPLC_MPY_EMBED_DEBUG_DIR` overrides the location). PYTHON.md §9
documents the mechanism; `tests/py_debug.rs` +
`tests/py_debug_drive.js` drive a real debug build headless in Node.

## Parallel compilation (and why no build system here)

The C→wasm stage compiles each translation unit in its own compiler
process (`min(TUs, cores)` workers) and then links - a single driver
invocation would compile its inputs sequentially on one core, and clang
has no `-j`; parallelism across TUs always means multiple compiler
processes, which is all make/ninja do underneath. The speedup is capped
by the largest TU (`Res0.c` includes `POUS.c`, i.e. the whole user
program); the glue, bridges and `Config0.c` ride along free. Per-TU
diagnostics are captured and printed whole, in source order, so parallel
compiles can't interleave mid-line in the engineering server's streamed build output.

Deliberately *not* CMake/make, even though `wasmplc-runtime-linux` uses CMake:
build tools earn their keep through repetition - same tree, built many
times, small deltas. This pipeline compiles freshly generated sources in
a throwaway tempdir on every request, so incrementality (the headline
feature) can never apply, a per-build configure step would be pure
overhead on Pi-class hardware, and cmake would become a *runtime*
dependency of the engineering server's build service (which otherwise needs only
the pinned zig, beside its `wasmplc-build`). scan_engine is the opposite case on
every count - hence CMake there.

```bash
# no matiec:
wasmplc-build spec examples/demo_mixer.vars.json examples/demo_mixer_logic.c -o /tmp/demo.wasm

# real matiec:
wasmplc-build st examples/demo_switch.st -o /tmp/demo.wasm \
    --matiec-bin /path/to/matiec/iec2c --matiec-lib /path/to/matiec/lib \
    --name demo-switch --version 0.1.0
```

Both build with the one wasm32 C compiler every WasmPLC build uses: zig's
clang, at the version `modkit/src/wasm_cc.rs` pins (`ZIG_VERSION`; DEVELOPMENT.md
"Why zig, pinned"), found as wasm_cc.rs says: `WASMPLC_ZIG`, else a `zig`
beside `wasmplc-build` (where the server's package ships it), else a
`ziglang` wheel of that version in an active virtualenv or the user's or
the system's Python (`pip install ziglang==` that version; the wheel's zig
runs without the Python), else `zig` on PATH - another version is refused
by name. `--aot` additionally runs `wamrc` if it's on
`PATH` (not bundled - building it from source links LLVM and is genuinely
slow, see `wasmplc-server/benchmarks/phase0/README.md`'s AOT section).

## The matiec spike

`ARCHITECTURE.md` §13 lists this as unstarted Phase 0 work: "matiec spike
- compile its generated C to wasm32 and run a real ST program through the
harness." Done, this session: `examples/demo_switch.st` (a seal-in latch
plus a pass-through, on located `%I`/`%Q` I/O) compiled by a real matiec
build, through `matiec_glue.c`, into a module a real
`wasmplc-runtime-linux/scan_engine` loads, validates, and runs - write to `di0`,
step, read `dout0` back out of the actual shared-memory mirror, correct;
same for the `sp`→`pv` pass-through. `tests/pipeline.rs` automates
this (skips gracefully without a configured matiec, since none is
bundled here - see above).

## Retain, multi-task, and other IEC languages - resolved

All three were open gaps after the initial matiec spike; all three are now
real, verified, and covered by `tests/pipeline.rs`.

**Retain is bridged**, not stubbed. matiec's own retain model is
per-variable flags on `VAR RETAIN` declarations (`.flags |=
__IEC_RETAIN_FLAG`), set via a `retain` bool threaded through `_init__()`
calls - but `MAIN_init__()` unconditionally resets every variable's
`.value` regardless of that flag; the flag is metadata for an external
persistence layer, not something matiec itself acts on. matiec does ship
a coarser built-in (`iec2c -O b`'s `config_backup__`/`config_restore__`),
but it snapshots the *entire* POU instance wholesale, which would
incorrectly carry non-retained state across a swap. `src/matiec_retain.rs`
builds the narrower, correct thing instead: it parses `VARIABLES.csv`'s
retain flag column and FB header lines (one per `PROGRAM` instance) to
generate a per-project `retain_layout.h` (a `retain_t` containing only
the flagged fields, laid out by the same algorithm `modkit/src/gen_layout.rs` uses)
and `retain_bridge.c` (field-by-field copies against matiec's real,
externally-linkable instance globals - never a raw `memcpy`, since
`retain_t`'s layout and the instance struct's layout are independently
computed). `matiec_glue.c` calls the restore function after
`config_init__()` when WasmPLC's own magic word says there's real state to
restore, and the backup function every scan so the scan engine's raw
retain-byte copy on an online swap always carries current values.
Verified against a real online swap between two loaded instances of the
same program - retained fields survive, process-image fields correctly
don't (`test_retain_survives_online_swap`).

**Multi-task configs work**, and needed a real fix, not just a test: matiec
computes `common_ticktime__` (the fastest configured `TASK`'s period) and
derives every other task's tick-modulo divisor relative to it -
`config_run__(tick)` assumes `tick` advances exactly once per
`common_ticktime__` of *real* elapsed time. The original `matiec_glue.c`
called it once per WasmPLC `scan()` instead, which only happened to look
right when the scan engine's period equalled the fastest task's - anything else
would have silently mis-timed every task. Fixed with an elapsed-time
accumulator: `scan(dt_us)` accumulates real nanoseconds and only calls
`config_run__()` (potentially more than once, to catch up) once a full
`common_ticktime__` has actually elapsed. `src/matiec_retain.rs`'s bridge also
generalizes to multiple `PROGRAM` instances, one set of retain fields per
instance. Verified with two tasks (10ms and 50ms) driven at a third,
unrelated scan engine rate (1ms): both fire at their configured real-time
rate, not once per `scan()` call (`test_multitask_timing`).

**Other IEC languages work** - matiec_glue.c operates entirely on matiec's
*output* C (`POUS.c`/`Config*.c`/`LOCATED_VARIABLES.h`), never its input
syntax, so nothing about it is ST-specific. Verified with IL (Instruction
List: `LD di0` / `ST dout0`) compiled through the identical pipeline
(`test_other_iec_language_il`). **SFC** should behave identically - matiec
parses textual SFC natively (grammar `sequential_function_chart`, backend
`generate_c_sfc.cc`; confirmed 2026-07-28 by compiling matiec's own
`tests/syntax/sfc/sfc.txt`) - but it is untried here. **LD/FBD do not
reach matiec at all**: the standard defines no textual form for them and
matiec's grammar carries only commented-out placeholders, so they must be
generated into ST first (spec/graphical-languages.md).

**v0 scope still holds:** single `RESOURCE` (wasmplc-core/spec/abi.md §3's own stated
v0 assumption), and nested/multi-resource configs raise a clear error
rather than silently mis-bridging (`src/matiec_retain.rs`'s FB-path-segment
check).

## `plctest.py` - testing the program, not the toolchain

Everything above tests that a program *builds*. `plctest.py` tests that a
program *behaves* - spec/languages.md §8.1, "pytest for your PLC
program":

```python
from plctest import PlcProgram

def test_seal_in_latch():
    with PlcProgram.build("motor.st") as plc:
        plc["start"] = True
        plc.tick()                    # one execution of the task
        assert plc["motor"] is True
        plc["start"] = False          # momentary button released
        plc.tick()
        assert plc["motor"] is True   # the latch holds
```

It drives a real `scan_engine` over its control socket rather than
embedding a second wasm runtime, so a test runs against the same engine,
ABI and scheduler the device does. Two things worth knowing before
writing tests with it:

- **`tick()` is one task execution, not one scan cycle.** The scan engine
  cycles at 1 ms while a task typically runs every 10 ms, so stepping
  raw cycles usually executes the program zero times and then reads a
  stale value that looks exactly like a real one. `advance(2.0)` moves
  two seconds of *program* time, which is how a `T#2s` timer is tested
  in milliseconds of wall clock.
- **Failures are loud.** A trap raises `PlcFault` with the runtime's own
  message, and an unknown symbol raises instead of reading `FALSE` -
  because after a trap the process image stops changing, and silence is
  indistinguishable from a correct answer.

`build()` takes an `.st`/`.il` file, a graphical document, or a whole
project directory, and keeps the build between runs (`$XDG_CACHE_HOME/wasmplc/plctest`). An
already-built artifact loads directly: `PlcProgram("motor.wasm")`.
Worked examples: `tests/test_plctest.py`. The toolchain's own tests drive
the same harness in Rust (`src/plctest.rs`, tested by `tests/plctest.rs`).

## `wasmplc-compare` - one project, both compilers

Before a project moves from matiec to iecf, `wasmplc-compare` (`src/plccompare.rs`) says whether
it behaves the same (wasmplc-core/spec/abi-revision.md §11, step 5):

    wasmplc-compare my_project/ --scans 5000 --random 7
    wasmplc-compare motor.st --stimulus presses.json

It builds the source with each compiler, runs both modules in their own
scan engine through plctest (`src/plctest.rs`), gives them the same inputs, and compares
after every scan: the process image byte for byte, and every other
variable both symbol tables have, by value.

    plccompare: demo_sfc.st
    matiec against iecf: 3 scans, an image of 4 bytes, 5 other variables
      note: 5 variables only iecf shows are not compared
      scan 3: RES0.INSTANCE0.RUNNING: matiec TRUE, iecf FALSE
      different: 1 thing, first at scan 3

- `--stimulus FILE`: writes as JSON, `[{"scan": 2, "set": {"start":
  true}}]`, applied to both before the scan after that many have run.
- `--random SEED`: a pseudo-random value to every input (%I) both have,
  before every scan.
- `--keep-going`: run every scan and count the scans each thing
  differed in, instead of stopping at the first.
- `--image-only`: the image alone.

It exits 0 when the two are the same, 1 when they differ, 2 when it
could not run (one compiler refused the source, or is not configured).
The same over N scans says nothing of other inputs; a difference is
conclusive. The differences already known - iecf following the standard
where matiec does not - are in `IECF.md`. From Rust:
`wasmplc_toolchain::plccompare::compare` returns the report, and
`compare_programs` takes any two loaded `PlcProgram`s. Worked examples:
`tests/compare.rs`.

## The two compilers' speed

The Python server's `benchmarks/compilers/bench.py` (not in this repository)
times one task run of each of its
programs (Annex F's PID among them) under matiec and under iecf,
interpreted and AOT. How it measures, what each program is, and the last
results: that benchmark's README, beside it in the Python server.

## `src/graphical.rs` - a diagram without a browser

The graph→ST generator for `.sfc`/`.fbd`/`.ld` is TypeScript living in
the Workbench (spec/graphical-languages.md §3), which used to make the
browser a *required* build step: a project directory was not buildable
from a checkout, so a diagram could not be built in CI or tested by
`plctest` at all.

`src/graphical.rs` runs that **same** TypeScript under Node, bundled at
`wasmplc-toolchain/wasmplc-build/graphical/generate.mjs`:

    node wasmplc-toolchain/wasmplc-build/graphical/generate.mjs <project-dir>            # payload as JSON
    node wasmplc-toolchain/wasmplc-build/graphical/generate.mjs <project-dir> -o <dir>   # written as files

One implementation, so a diagram cannot compile one way on screen and
another way in CI - the same reasoning that keeps `plctest` on the real
wasmplc-scan. spec/graphical-languages.md §12 records the vendor survey
behind that choice (nobody ships two generators; Beremiz ships a CLI
over its one) and the options rejected.

The bundle is committed, and
`tests/headless_generate.rs::test_the_committed_bundle_is_not_stale`
fails if it drifts from the TypeScript. That one test is what separates
"one generator, invoked headlessly" from "two generators that agree for
now". After editing anything the generator reaches:

    cd workbench && pnpm run build:generator   # then commit the .mjs
