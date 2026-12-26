# matiec internals - a reference

Everything below was learned by actually building matiec (`beremiz/matiec`,
autotools: `autoreconf -i && ./configure && make`, needs bison/flex/g++)
and inspecting its real generated output - not from matiec's own docs,
which are thin. This is the knowledge `modkit/src/gen_layout.rs`, `matiec_glue.c`,
`src/matiec_retain.rs`, and `src/matiec_symbols.rs` depend on; if you're touching
any of those, read this first. `wasmplc-toolchain/wasmplc-build/README.md` documents *our*
pipeline; this documents *matiec's* internals, one layer down. §9 is how
matiec's glue meets `wasmplc-core/spec/abi.md`, section by section.

## 1. The compilation model

`iec2c` compiles one `.st`/`.il`/`.ld`/... file containing `PROGRAM`,
`FUNCTION_BLOCK`, `FUNCTION`, and `CONFIGURATION` declarations. It needs
`-I <path to matiec's lib/>` (the standard IEC function-block library,
`ieclib.txt` etc.) or it fails immediately with a missing-file error -
easy to forget, the error message doesn't say what's actually missing.

```
iec2c -r -I /path/to/matiec/lib my_program.st
```

`-r` switches on Ed.3's references - `REF_TO`, `REF()`, `^`, `NULL` -
which matiec leaves off by default ("an IEC 61131-3 v3 feature", its
`-h` says). WasmPLC's build passes it: iecf has references, and a
project that uses them must build with either compiler. matiec's other
switches stay off; its non-standard ones (`-R` REF_TO ANY, `-a`, `-i`,
`-b`, `-l`, `-p`) would let a program build here and nowhere else.

Output lands in the current working directory (not relative to the input
file), one set of files per `CONFIGURATION` in the source:

| File | Contents |
| --- | --- |
| `POUS.h` | One `typedef struct {...} <POU>_data__;` per `PROGRAM`/`FUNCTION_BLOCK`, declared via the `__DECLARE_LOCATED`/`__DECLARE_VAR` X-macros (§3) |
| `POUS.c` | `<POU>_init__()`/`<POU>_body__()` for every POU - `static`, because both `Config*.c` and `Res*.c` `#include` it inline (see §6, a real gotcha) |
| `Config<N>.c/h` | `config_init__()`, `config_run__(tick)`, `common_ticktime__` (§5) |
| `Res<N>.c` | Per-`RESOURCE` task dispatch - `RES<N>_init__()`, `RES<N>_run__(tick)`, and the real instance globals (§5) |
| `LOCATED_VARIABLES.h` | X-macro list of every `AT %...` variable (§4) |
| `VARIABLES.csv` | Flat variable list: paths, types, retain flags (§7) |

Useful `-O` flags (`iec2c -O <flags> file.st`, comma-separated):
`l` line directives, `p` one file pair per POU, **`b` generate
`config_backup__`/`config_restore__`** (§6 - a built-in wholesale
state-snapshot mechanism, not the one we actually use).

## 2. The accessor model: `.value` / `.flags`, not raw C types

Every IEC-typed variable in generated code is wrapped:
`__IEC_BOOL_t di0;` for a plain variable, `__IEC_BOOL_p di0;` for a
*located* one (a pointer variant). Access always goes through macros
(`lib/C/accessor.h`), never the field directly:

```c
#define __GET_VAR(name, ...)      name.value __VA_ARGS__
#define __SET_VAR(prefix, name, suffix, new_value) \
    if (!(prefix name.flags & __IEC_FORCE_FLAG)) prefix name.value suffix = new_value
#define __GET_LOCATED(name, ...)  ((*(name.value)) __VA_ARGS__)
#define __SET_LOCATED(prefix, name, suffix, new_value) \
    if (!(prefix name.flags & __IEC_FORCE_FLAG)) (*(prefix name.value)) suffix = new_value
```

Two things worth knowing:
- **`.flags` carries a force bit** (`__IEC_FORCE_FLAG`) matiec itself
  understands and every `__SET_*` macro respects - matiec has force
  support baked in at the variable-access level. Not used by
  `matiec_glue.c` currently (spec/API.md forces aren't implemented
  anywhere in this repo yet), but it's there if that ever gets wired up.
- **Located variables are one level of indirection further**: `.value`
  for a located variable is a *pointer*, not the value - `__GET_LOCATED`
  dereferences it. That's the mechanism §4 hooks.

Generated program bodies read like this (real output, `IF di0 THEN dout0
:= TRUE; END_IF;`):

```c
if (__GET_LOCATED(data__->DI0,)) {
    __SET_LOCATED(data__->,DOUT0,,__BOOL_LITERAL(TRUE));
};
```

## 3. Located variables: `LOCATED_VARIABLES.h` and the X-macro trick

Every `AT %...` variable in the source produces one line here, e.g. for
`di0 AT %IX0.0 : BOOL;`:

```c
__LOCATED_VAR(BOOL,__IX0_0,I,X,0,0)
```

Arguments: `(iec_type, mangled_name, io_class, size_class, address...)`.
`io_class` is `I`/`Q`/`M` (input/output/memory) - this is where
`src/matiec_symbols.rs` gets the `input`/`output` flag from. `size_class` is
`X`/`B`/`W`/`D`/`L` (bit/byte/word/dword/lword). **The mangled name is
derived from the hardware address, not the ST variable name** - matiec
never records "di0" anywhere near this line; the friendly name only
exists in `VARIABLES.csv` (§7), positionally correlated.

This file is meant to be **included multiple times with a different
`__LOCATED_VAR` definition each time** - a classic X-macro list. matiec's
own reference host (`matiec/tests/plc.c`) does it in two passes: declare
raw storage, then declare a pointer alias into it:

```c
#define __LOCATED_VAR(type, name, ...) type __##name;
#include "LOCATED_VARIABLES.h"
#undef __LOCATED_VAR
#define __LOCATED_VAR(type, name, ...) type* name = &__##name;
#include "LOCATED_VARIABLES.h"
#undef __LOCATED_VAR
```

That gives every located variable its own independent global. `matiec_glue.c`
does the same two-pass trick but targets **struct fields** instead -
`type name;` inside a `typedef struct {...} process_image_t;`, then
`type *name = &PI.name;` - so WasmPLC gets one contiguous,
offset-addressable region (wasmplc-core/spec/abi.md §2) instead of matiec's default
"every located variable is its own global" layout. Same input file, two
different consumers, zero changes needed to matiec itself.

`POUS.h`'s struct declares located fields with `__DECLARE_LOCATED(type,
name)` → `__IEC_type_p name;`, and `<POU>_init__()` binds it to the real
storage via `__INIT_LOCATED(type, location, name, retained)`, which
resolves `location` (`__IX0_0`) as `extern type *location;` - i.e. it
expects the *second* X-macro pass (the pointer-alias one) to already
exist as a real external symbol by the name `__IX0_0`. This is why the
pointer-alias pass has to produce a symbol named exactly the mangled
name, not something else.

## 4. Retain: a flag, not a mechanism

`VAR RETAIN x : INT; END_VAR` produces `__DECLARE_VAR(INT,X)` in
`POUS.h` - **structurally identical to a plain `VAR`**, nothing
retain-specific in the struct itself. The difference shows up only in
`<POU>_init__()`:

```c
__INIT_VAR(data__->COUNTER,0,1)   /* VAR RETAIN: retained arg is a literal 1 */
__INIT_LOCATED(BOOL,__IX0_0,data__->DI0,retain)  /* located: uses the runtime `retain` param */
```

`__INIT_VAR(name, initial, retained)` expands to `name.value = initial;
name.flags |= retained ? __IEC_RETAIN_FLAG : 0;` - **the value gets reset
unconditionally, every single call**, regardless of the flag. The flag is
pure metadata for an external persistence layer to consult; matiec itself
never skips re-initialization based on it. This is the single most
important thing to understand about matiec's retain model, and the reason
`src/matiec_retain.rs` exists instead of a one-line fix.

matiec does ship a built-in answer to "persist state across a restart":
`-O b` generates `config_backup__`/`config_restore__`, which `memmove` the
**entire POU instance struct** wholesale (`_backup__(&INSTANCE0,
sizeof(INSTANCE0), buffer, maxsize)`) - not filtered by the retain flag at
all. Using this directly would incorrectly carry non-retained variables
(a first-scan flag, a temporary accumulator) across a swap, which a real
ST program can depend on resetting. `src/matiec_retain.rs` builds the
narrower, correct thing: it reads the retain flag from `VARIABLES.csv`
(§7) to find *which* fields, and generates field-by-field copies against
the real instance global (§5) instead of a wholesale memcpy.

## 5. Multi-task: `common_ticktime__` and the instance naming convention

One `CONFIGURATION` → one `Config<N>.c` with:

```c
unsigned long long common_ticktime__ = 10000000ULL * 1ULL; /* ns, the FASTEST task's period */
void config_init__(void) { RES0_init__(); }
void config_run__(unsigned long tick) { RES0_run__(tick); }
```

One `RESOURCE` → one `Res<N>.c` with the real per-task dispatch:

```c
FAST_PROG_data__ RES0__FAST_INST;   /* real, externally-linkable global - no `static` */
SLOW_PROG_data__ RES0__SLOW_INST;

void RES0_run__(unsigned long tick) {
    FAST_TASK = !(tick % 1);   /* fastest task: divisor 1, fires every tick */
    SLOW_TASK = !(tick % 5);   /* a task 5x slower: divisor = its period / common_ticktime__ */
    if (FAST_TASK) FAST_PROG_body__(&RES0__FAST_INST);
    if (SLOW_TASK) SLOW_PROG_body__(&RES0__SLOW_INST);
}
```

**`tick` is assumed to advance exactly once per `common_ticktime__` of
real elapsed time** - matiec computes every other task's divisor relative
to the fastest one and expects the *caller* to get the cadence right.
Calling `config_run__(tick++)` once per host scan cycle is only correct
if the host's own scan period happens to equal `common_ticktime__`;
`matiec_glue.c` instead accumulates real elapsed nanoseconds and only
advances `tick` (possibly more than once, to catch up) once a full
`common_ticktime__` has actually passed.

**Instance global naming convention**, load-bearing for `src/matiec_retain.rs`'s
generated `extern` declarations: `{RESOURCE_NAME}__{PROGRAM_INSTANCE_NAME}`,
type `{POU_TYPE}_data__` - visible directly in the `Res<N>.c` snippet
above. Not `static`, so referencing it from a separate translation unit
(matiec_glue.c / retain_bridge.c) with a matching `extern` declaration
works. This convention is consistent across every matiec output this
session inspected but isn't documented anywhere as a stable contract -
treat it as "observed to hold," not "guaranteed by matiec's own docs."

## 6. `VARIABLES.csv`: the one cross-reference matiec provides

```csv
// Programs
0;CONFIG0.RES0.INSTANCE0;MAIN;

// Variables
0;FB;CONFIG0.RES0.INSTANCE0;CONFIG0.RES0.INSTANCE0;MAIN;;0;
1;IN;CONFIG0.RES0.INSTANCE0.DI0;CONFIG0.RES0.INSTANCE0.DI0;BOOL;BOOL;0;
3;VAR;CONFIG0.RES0.INSTANCE0.COUNTER;CONFIG0.RES0.INSTANCE0.COUNTER;DINT;DINT;1;

// Ticktime
10000000
```

**The configuration's name is matiec's, not the ABI's.** Every path here
begins with it (`CONFIG0.`), and everything in this toolchain that reads
matiec's output works on those paths. A module's symbol table carries
IEC's path, which begins with the resource (`RES0.INSTANCE0.COUNTER`; a
global of the configuration by its name alone - `wasmplc-core/spec/abi.md` §4):
`matiec_symbols.iec_paths` drops the first segment where the symbols
leave the toolchain (`wasmplc-build`), and nowhere before.

Semicolon-separated, comment lines start `//`. Columns (0-indexed):
`[0] index`, `[1] kind`, `[2] friendly dotted path`, `[3] path again`,
`[4] IEC type`, `[5] type again`, `[6] retain flag (0/1)`.

`kind` values that matter here: **`FB`** - one line per `PROGRAM`
instance (the CONFIGURATION/RESOURCE/INSTANCE root); column `[4]` is the
POU type name, used to build the `{TYPE}_data__` instance type (§5).
**`IN`/`OUT`/`MEM`** - located variables, in the *same declaration order*
as `LOCATED_VARIABLES.h`'s entries, which is the only way to attach a
friendly name to a mangled one (matiec doesn't cross-reference them
itself - `src/matiec_symbols.rs` pairs them positionally, sanity-checked by
count). **`VAR`** with `[6]=1` - a `VAR RETAIN` field; `[6]=0` for a
plain (non-retain, non-located) `VAR`, which doesn't appear in
`LOCATED_VARIABLES.h` at all and has no external visibility through this
pipeline (no located binding, no retain binding - purely internal FB
state, invisible to WasmPLC's ABI, and correctly so: it's not supposed to
be a process-image or retain variable).

## 7. Gotchas actually hit this session

- **Strict `;` after every `END_IF`/`END_FOR`/etc.** - real IEC ST syntax,
  not optional the way some looser tools treat it. A Monarch syntax
  highlighter (`workbench/src/lib/editor/st-language.ts`) won't catch
  this; matiec will.
- **Never compile `POUS.c` as its own translation unit.** `Config<N>.c`
  and `Res<N>.c` both `#include "POUS.c"` inline (hence its functions are
  `static` - avoiding duplicate symbols across the two). Passing it
  separately to the compiler alongside them produces confusing,
  misleading errors (a missing-header error on an *unrelated* file, not
  an error pointing at `POUS.c` itself) because it's missing the header
  prologue its includer already pulled in. `wasmplc-build` filters it out of
  the source glob explicitly.
- **`iec_std_lib.h` redirects its libc calls** (`iec_lib_snprintf`,
  `iec_lib_memcpy` → `__builtin_memcpy`, `iec_lib_sin`, ...) so the
  generated code names no libc function directly, which is why compiling
  matiec output for wasm32 with `-nostdlib` works at all. **But the
  redirects still have to land somewhere**, and matiec defines none of
  them: the runtime is expected to (matiec `7810b244`, "PLC only calls
  Runtime, not libC directly", 2025-08; Beremiz's runtimes pass each one
  to libc, beremiz `f28549b9`). A program that uses one we do not supply
  fails at LINK with `wasm-ld: undefined symbol: ...`. Measured
  2026-10-03, one statement per build:

  | needs | used by | state |
  | --- | --- | --- |
  | `memcmp` | `=`, `<`, `>` between STRINGs, `STRING_TO_BOOL` | `matiec_glue.c` defines it (2026-10-03) |
  | `iec_lib_sqrt`, `_sin`, `_cos`, `_tan`, `_asin`, `_acos`, `_atan`, `_exp`, `_log`, `_log10`, `_pow`, `_fmod` | `SQRT`, `SIN`, ..., `LN`, `LOG`, `EXP`, `EXPT`, `STRING_TO_REAL` (pow), `REAL_TO_INT` and every rounding conversion (fmod) | `matiec_glue.c` wraps them, Beremiz-style; the functions are musl's, in `wasmplc-toolchain/modkit/libm/` (its README), 2026-10-03 |
  | `iec_lib_snprintf` | `INT_TO_STRING`, `REAL_TO_STRING`, `TIME_TO_STRING` - anything *to* a string | `matiec_glue.c` wraps it; the `vsnprintf` is musl's, in `wasmplc-toolchain/modkit/printf/` (its README), 2026-10-03 |

  `CONCAT`, `LEN`, `LEFT`, `FIND` and `STRING_TO_INT` need nothing and
  link. Everything in the table links now.
- **`REAL_TO_STRING` / `LREAL_TO_STRING` are WasmPLC's, not matiec's.**
  matiec prints both with `"%.10g"` - `'0.1000000015'` for a REAL 0.1;
  WasmPLC prints 7 significant digits for a REAL, as CODESYS does, and 15
  for an LREAL (`matiec_overrides.h`, force-included by `wasmplc-build`;
  spec/standard-functions.md §3 is the decision).
- **`iec_lib_fmod` was the first of them found** - `__real_round()`
  calls it, so every `REAL_TO_INT` failed at LINK in a program doing
  nothing exotic (scaling an analog output). matiec calls it only with
  y=1, to implement IEC's round-half-to-EVEN, which
  `examples/demo_real_to_int.st` and its test in `tests/pipeline.rs`
  pin: 2.5 rounds to 2 and 3.5 rounds to 4, so a truncating or
  round-half-away fmod would link and be silently wrong. It was a
  hand-written loop in `matiec_glue.c` until 2026-10-03; it is musl's now,
  with the rest (`examples/demo_math.st` checks them all).
- **`TIME __CURRENT_TIME;`** is a real global generated code reads for
  TIME-typed operations - declared, not defined, by matiec's headers; the
  host must provide it (`matiec_glue.c` does).
- **`+ - * /` on TIME, TOD and DT call a name nothing defines.** iec2c's
  ST printer writes `_____time_add(...)` (it prefixes `___` to the name
  `__time_add`); the library defines only `__time_add`, so a program
  doing `t + T#10ms` failed to build with "call to undeclared function
  '_____time_add'". `matiec_overrides.h` points the four names at
  matiec's own functions (spec/standard-functions.md §2a). Measured on
  7949c0b; IL writes the bare name and was never affected.
- **A variable named `lt`, `dt` or `tod` breaks the parse** - a standard
  function's and two types' names, which matiec reserves whatever the
  case (measured; `t` and `d` are fine). The message misleads: "invalid
  located variable declaration" on a variable that has no `AT`.
- **A single `VAR ... END_VAR` block can't mix located (`AT %...`) and
  non-located declarations.** `di0 AT %IX0.0 : BOOL;` and `run_hours :
  REAL;` in the *same* block fails with `invalid located variable
  declaration` - and matiec's line number points at the non-located line,
  not the located one, which sends you looking in the wrong place. With
  the located line AFTER a plain one the words change again: `invalid
  variable(s) declaration`, on the located line. Give located and
  non-located variables their own `VAR` blocks (see
  `examples/demo_switch.st`, or the Workbench's default project in
  `workbench/src/lib/stores/project.svelte.ts`). CODESYS takes both in one
  block; matiec's rule stays, and since 2026-10-13 `wasmplc-build` says it
  after either message, in one sentence, when the block really does mix
  the two (`src/matiec_hints.rs` - florin hit it adding `temp_sp AT %MD0 :
  REAL` beside his other variables). A variable named `dt` draws the
  same words and gets no hint.

## 8. matiec's own values, and where they meet the ABI

The ABI holds a time as IEC's 64-bit nanoseconds and a STRING[n] as
n + 1 zero-ended bytes (`wasmplc-core/spec/abi.md` §6). matiec holds neither so, and
`matiec_values.h` converts each where the retain and aux bridges copy a
value into or out of a region (`src/matiec_values.rs` writes the calls):

- TIME, DATE, TOD and DT are `IEC_TIMESPEC`, a 64-bit count of seconds
  and a 32-bit count of nanoseconds, packed, both of one sign once
  normalised. Past the 292 years 64 bits of nanoseconds reach, the
  region's value is clamped.
- STRING is `IEC_STRING`, a length byte and 126 bytes, every STRING the
  same size: a matiec program's strings are all `STRING[126]`, 127
  bytes in a region. A zero byte inside one ends it as seen from
  outside, and a retained one comes back cut there.

What follows was `wasmplc-core/spec/abi.md` §6 until 2026-11-15, when the regions
held these structures as they were. It stays true of matiec, and of
what a program compiled by it computes.

**The time types and STRING were matiec's own bytes in the regions -
DECIDED 2026-10-04, florin: *"we need to stick to matiec and not force
CODESYS following!"***
A symbol's bytes are what the program holds, copied as they are: the aux
and retain bridges assign matiec's struct to matiec's struct, with no
conversion on the device. TIME used to be converted to i64 microseconds
on its way into the region - a WasmPLC invention, and the reason a `VAR
RETAIN` TIME did not compile at all (the bridge assigned a 12-byte struct
to an `int64_t`).

Both structs are declared `packed` in matiec's `iec_types.h`, so they
align to one byte; `modkit/src/gen_layout.rs` lays them out that way (`PACKED`) and
every generated bridge carries a `_Static_assert` per field, so a layout
the compiler disagrees with fails the build rather than showing a
neighbour's bytes in a watch.

What the big vendors do, for the record - and where matiec differs, it is
documented here, not overridden:

| | matiec (WasmPLC) | CODESYS / TwinCAT |
| --- | --- | --- |
| TIME | 64-bit s + ns, signed | 32-bit ms, 0 to 49 days |
| LTIME | not supported | 64-bit ns |
| DATE / DT | s since 1970 (+ ns) | 32-bit s since 1970 |
| TOD | s since midnight (+ ns) | 32-bit ms since midnight |
| LDATE / LTOD / LDT | not supported | 64-bit ns |
| `DINT_TO_TIME(1500)` | **1500 seconds** | T#1s500ms (ms) |
| STRING | length byte + 126, fixed | `STRING(80)` by default, 81 bytes with the 0 terminator |
| STRING characters | bytes, no encoding | Latin-1 by default, UTF-8 by option |

Siemens (S7-1200/1500) agrees on the widths and differs on the sign: TIME
is 32-bit ms from -24 to +24 days, LTIME 64-bit ns, both signed.

The conversion row is the one to warn people about: a program carried
over from CODESYS that sets a timer with `DINT_TO_TIME(ms)` waits a
thousand times longer here, because matiec's integer-to-TIME counts
seconds (`__int_to_time`, `iec_std_lib.h`; `TIME_TO_DINT` likewise).
Sources: CODESYS online help, *Data type: TIME, LTIME*, *Data type: DATE*,
*Data Type: STRING* and *UTF-8 Encoding*; Beckhoff InfoSys, *Date and time
data types* and *STRING*; Siemens S7 system manual, *Time and date data
types*; for the conversion, CODESYS Forge (INT_TO_TIME(1000) is T#1s).

## 9. How matiec's glue meets the ABI

`wasmplc-core/spec/abi.md` says what every module must do and declare; this says how
a module built by matiec does it. It was in `wasmplc-core/spec/abi.md` until
2026-11-16, when the contract was made to name no compiler
(`wasmplc-core/spec/abi-revision.md` §10). iecf's counterpart is `wasmplc-toolchain/wasmplc-build/IECF.md`,
"How the glue meets the ABI". Each part below names the section of
`wasmplc-core/spec/abi.md` it implements.

Four of the files named here are not matiec's: `src/task_config.rs`,
`src/project_io.rs`, `src/project_globals.rs` and `src/py_tasks.rs` are the shared
front's and back's, used for both compilers (named `matiec_*.py` until
2026-11-16). The `matiec_*.rs` files are matiec's alone.

### 9.1 No allocation (abi.md §1)

matiec's generated C reserves all its memory statically - the POU
instances are globals of `Res<N>.c` (§5) - and allocates nothing, so it
meets the ABI's allocation-free rule as it is.

### 9.2 The process image: a shadow, copied in and out (abi.md §2a)

matiec's generated code reaches a located variable through whole-typed
per-variable storage (§3) and cannot address a packed bit. The glue
keeps that storage as a private *shadow* and moves values at scan
boundaries: `scan()` begins by loading **every** located variable (I, Q,
and M - the packed image, not the shadow, is the authoritative state:
host writes to outputs between scans must be seen, and a program may
read its own outputs) and ends by writing back the Q/M variables **whose
values the scan actually changed** (diff against a snapshot taken after
copy-in). The diff is what makes a wide view declared for bulk *reading*
(`%QB0`) coexist with individual bit writes (`%QX0.1`) without the stale
byte clobbering the fresh bit. Genuinely conflicting writes to
overlapping Q/M locations within one scan resolve in declaration order -
the later declaration wins - which the toolchain warns about at build
time. `init()` ends with one full (non-diffed) Q/M mirror so the packed
image holds the IEC cold defaults before anything observes it. A program
writing an I-class shadow variable gets no write-back: the inputs are
the runtime's to write.

Two variables at one address are therefore two shadows, not one memory -
one of the places iecf, which uses the image in place, behaves
differently (`wasmplc-toolchain/wasmplc-build/IECF.md`, "Where a program behaves differently").

**At a Python breakpoint** (a debug build, `wasmplc-toolchain/wasmplc-build/PYTHON.md` §10)
the scan stands part way through a tick, after its IEC tasks. The
retain and aux regions are copied out there, so the host reads what
those tasks left (abi.md §2b). The image is not: a Python task reads it
as last published, a scan behind, and must read the same after the stop
as it would have without one - so at the stop the image shows the scan
before, the one thing here abi.md §2b's "the regions hold what the
program had left" does not hold for. It is copied out when the resume
has finished the tick (`wasmplc_dbg_resume`, in the glue). Until
2026-11-17 it was not copied out at all for that tick: the next scan
copied the image in over the shadow, and what the IEC tasks had written
to `%Q` and `%M` in a tick a breakpoint stopped was lost
(`matiec_py_debug_regions.rs`).

### 9.3 Tasks: matiec's tick and dispatch (abi.md §3, §4 `wasmplc.tasks`)

One module, one `scan` entry point, **matiec's own internal cooperative
multi-rate dispatch.** All the `TASK`s of the CONFIGURATION compile into
the same module, and `scan(dt_us)` accumulates elapsed time and calls
`config_run__` once per elapsed matiec tick (`common_ticktime__`, §5),
which dispatches every due task's `PROGRAM` body. Cooperative and
single-threaded, which is what matiec itself does.

The CONFIGURATION is rendered from the project's task model by
`wasmplc-toolchain/wasmplc-build/src/task_config.rs` (the shared front's, also used for iecf),
and `wasmplc-build --config` appends it after the POUs.

`task_run(idx)` is generated by `wasmplc-toolchain/wasmplc-build/src/matiec_tasks.rs`
(`generate_task_bridge`), calling task `idx`'s body directly. A
CONFIGURATION it cannot parse - several RESOURCEs, a non-INTERVAL task -
fails the build rather than shipping a module without it.

`wasmplc.tasks` from matiec's output: `name` is the TASK's identifier as
matiec writes it, upper case; `interval_us` is the task's divisor times
`common_ticktime__`; `divisor` is the modulo of the task's gate in
`RES0_run__` (`TASK = !(tick % divisor)`). matiec computes
`common_ticktime__` as the greatest common divisor of the declared
intervals (`src/matiec_tasks.rs`, verified: 20 ms and 30 ms tasks yield a
10 ms tick), so its tick is the ABI's. A Python task's divisor is read
from the same gating assignments (`Matiec.time_base`); matiec gives no
`priority`.

### 9.4 The current-task marker: patching `Res0.c` (abi.md §3b)

The glue maintains the marker by adding two stores around each dispatch
site in matiec's generated resource file (`src/matiec_tasks.rs`,
`instrument_task_dispatch`), leaving matiec's dispatch, gating and order
untouched. Linker `--wrap` would be the tidier mechanism and does
**not** work: matiec's `Res0.c` `#include`s `POUS.c`, so each body is
defined in the same translation unit as its call, the reference never
reaches the linker, and the wrapper is silently never called.

The patch finds a task by its POU body, so a CONFIGURATION whose tasks
share a single body (two tasks driving instances of the same PROGRAM
type) cannot be told apart: the module omits the marker, and its
watchdog faults name no task rather than the wrong one.

The run counter matters with matiec because the scan engine's period
often exceeds matiec's common tick: the glue's catch-up loop runs
`config_run__` once per elapsed tick, so a 1 ms task under a 10 ms scan
executes ten times inside one `scan()`.

### 9.5 matiec's path through the build (abi.md §4a)

    project (ST/graphical/Python + io_map.json + wasmplc.json)
        |
        |  task_config.rs   CONFIGURATION from wasmplc.json `config`
        |  project_io.rs       located VAR_GLOBALs from io_map.json
        v
    generated ST  --iec2c-->  C  --clang wasm32-->  plain .wasm
        |
        |  matiec_symbols.extract_symbols()   paths, types, OFFSETS
        |  project_io.generate_io_manifest()   reuses those same offsets
        |  matiec_tasks.parse_tasks()         names, periods, divisors
        v
    wasm_sections.inject_identity_and_symbols()
        appends wasmplc.identity / .symbols / .tasks / .io

`matiec_symbols.iec_paths` turns matiec's paths into IEC's (§6) where
the symbols leave the middle.

### 9.6 Retained variables: the retain bridge (abi.md §5)

`src/matiec_retain.rs` generates the retain region and field-by-field copies
between it and the real instance globals (§4, §5 above), and with them
`retain_backup` and `retain_restore`. The changed-layout migration was
verified end to end through real matiec and the scan engine
(`wasmplc-toolchain/wasmplc-build/tests/pipeline.rs`,
`test_retain_migration_changed_layout`): a variable carried across an
offset shift *and* a size change, two additions landing on their cold
defaults, one removal, all reported.

A function block is kept member by member - a RETAIN instance (`t :
TON;`) whole, and `VAR RETAIN` inside a function block in any instance
of it. Its members are reached through the PROGRAM instance that holds
it (`RES0__P0.T.EN.value`) and named in the region by their whole path
under it (`P0__T__EN`), so two instances never share a field. Until
2026-10-22 the bridge took a nested instance for a program global and
the build failed to link.

### 9.7 The aux region: a backup, and the interface filter (abi.md §5a)

The aux region is a **backup-only** copy: the glue writes it at the end
of every `scan()` call, and there is no `aux_restore`. Once the host
names the window it reads (`aux_window`, wasmplc-core/spec/abi.md §5a), only the
fields in that window are written (`wasmplc_aux_backup_window`, the
one generated copy of each field: the whole region is the window from 0
to its end), none for an empty one - entered
at the window's first field, found in a table of the fields' offsets,
and left at the first past it, so a small window runs only its own
fields' code (a test before every field ran them all: on an ESP32-S3,
whose code runs from flash, that cost as much as copying them); a host
that never names one gets every field, as before
(`aux_window.rs`). Every field is
recomputed live by the program each scan (a timer's `ET` is only ever
meaningful as "what did the program just compute"), so a fresh instance
simply starts with whatever `init()` leaves there.

**Which fields land here, and why not everything:** matiec's compiled
output makes no distinction between a function block's real public
interface (`VAR_INPUT`/`VAR_OUTPUT`) and its private internal state (e.g.
`TON`'s own `STATE`/`PREV_IN` bookkeeping) - both show up identically in
its variable table. `wasmplc-toolchain/wasmplc-build/src/matiec_fb_interface.rs` resolves this by
parsing the function block's own `VAR_INPUT`/`VAR_OUTPUT` declarations -
from the project's source for a user-defined `FUNCTION_BLOCK`, or from
matiec's own standard-library source for a built-in one like `TON` - and
only bridges fields that are genuinely part of that declared interface.
So a function block's own VARs stay hidden. Scope: function block
instances declared directly inside a `PROGRAM` instance, not nested
inside another function block instance (the same single-level boundary
the retain bridge draws); `VAR_INPUT`/`VAR_OUTPUT` only, not
`VAR_IN_OUT`.

### 9.8 Writing a variable with no address (abi.md §5c)

The retain and aux regions are the glue's copies, refreshed from the
real variables at the end of every scan, and matiec's real variables are
instance globals the host cannot find - which is why the program writes
the value itself. The write box is 256 bytes (a matiec `STRING`, the
largest value, is 127). `write_var` is generated per program, one `case`
per variable (`wasmplc-toolchain/modkit/src/gen_layout.rs` `write_function`, called by
`src/matiec_aux.rs` and `src/matiec_retain.rs`). A Python `RETAIN` key has no
instance global, so it is not in it.

What a function block does with a written pin is its own logic: matiec's
`TON` leaves a written `Q` alone while it times.

### 9.9 The I/O manifest (abi.md §5b)

`wasmplc-toolchain/wasmplc-build/src/project_io.rs` (the shared front's and back's) parses
`io_map.json`, generates its channels' `VAR_GLOBAL ... AT ...`
declarations into the build's temporary source copy - inline, adding no
lines, so matiec's line numbers still match the user's source - and
injects the matching `VAR_EXTERNAL` per POU so program text references
the name without declaring it. After compilation
`generate_io_manifest()` cross-references the map against the same
compiled variable layout `src/matiec_retain.rs`/`src/matiec_aux.rs` read.
Contiguity is by construction - `src/project_io.rs` emits each device's
same-direction channels consecutively - and then verified against the
compiled offsets anyway: the build fails loudly (`SpecError`) if the
layout matiec actually produced isn't contiguous, the same
fatal-on-mismatch posture the retain/aux bridges take.

### 9.10 Values (abi.md §6)

The conversions of a time and a string are §8's.

**Latin-1, and why not UTF-8.** matiec has no encoding, and its lexer
refuses any byte above 127 in a literal (measured: `'héllo'` fails to
parse in UTF-8 and in Latin-1), so a program spells such a character by
its code - `'$E9'`. (UTF-8 was proposed first, on the belief that an `é`
typed in the editor would reach the program; measuring the lexer showed
it cannot.)

**How the Workbench draws a time.** DATE, TOD and DT in the text
matiec's own `DATE_TO_STRING`, `TOD_TO_STRING` and `DT_TO_STRING` give
(`D#2026-10-04`, `TOD#14:30:15.250000`, `DT#2026-10-04-14:30:15`). TIME
keeps the short form (`1.14s`): matiec's `T#0d0h0m1s140ms` is too wide
for a diagram's pin row.

**No time at an address.** matiec refuses `AT %QL0 : TIME` ("Bit size
of data type is incompatible with bit size of location").

**`STRING[n]` crashes matiec itself** (spec/io-tags.md §7), so every
STRING is the full 127 bytes in its own memory (126 characters, §8).

**Enumerations.** matiec lists no enumeration in `VARIABLES.csv`, so one
is not a symbol: the aux region leaves it out (the build names it in a
note), and `RETAIN` on one is refused by name, since leaving it out
would silently drop what RETAIN asks for (`src/matiec_aux.rs`,
`src/matiec_retain.rs`).

**Arrays and structures, expanded from the program text.** An array or
a structure never reaches the bridges from matiec: its `VARIABLES.csv`
lists neither, and its generated C drops their RETAIN as well. Until
2026-10-22 a RETAIN one built and kept nothing, silently; for a day it
was refused by name; since 2026-10-23 it is kept, element by element
(`matiec_retain.retained_aggregate_fields`):

- **Found** by what the program text declares RETAIN against what matiec
  listed under each instance of the declaring POU
  (`dropped_retain_aggregates`); its type read off the text, through its
  TYPE blocks.
- **Expanded** into elementary values, each an ordinary retained symbol
  (`wasmplc-core/spec/abi.md` §6), in a program, a function block (every instance),
  the CONFIGURATION or globals.gvl. Each has its own place in the retain
  region and its own C path into matiec's data, which indexes its tables
  from 0 (`RES0__P0.G.value.table[1][1]`).
- **Refused by name**, at the line written, what cannot be kept: an
  element type with no row in `wasmplc-core/spec/abi.md` §6 (an enumeration), bounds
  that are not plain numbers, a structure declared inside a structure,
  and more than 512 retained values in all.

An array or structure that is not RETAIN takes the same expansion into
the aux region since 2026-10-23 (`matiec_aux._aggregate_groups`), where
an elementary variable is a symbol there - a program's own variables, a
function block's VAR_INPUT and VAR_OUTPUT (one level deep, §9.7), and
the CONFIGURATION's globals.

