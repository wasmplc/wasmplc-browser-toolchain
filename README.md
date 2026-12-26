# wasmplc-toolchain

WasmPLC's toolchain, built to WebAssembly: one set of compilers, which an
engineering server and a web browser (or Node) both run, with no native
tools: checkers for Structured Text, MicroPython, C and C++, and a complete
build of Structured Text and MicroPython programs to WebAssembly.

| Language | Checker | Corresponds to | Size |
|---|---|---|---:|
| Structured Text (and LD, FBD, SFC through it) | iecf's check (`iecf/`) | iecf, same version and commit | 1.9 MB |
| MicroPython | MicroPython's own compiler, check only (`micropython/`) | MicroPython, same commit | 165 KB |
| C | Aro, the C front end inside zig (`aro/`) | zig, same version | 1.6 MB |
| C++ | clang's front end, at the LLVM release inside zig (`clang/`) | zig, same version | 21 MB (6.4 MB gzipped) |

Each checker is a WebAssembly file that checks source and produces nothing
else. iecf and MicroPython's are the compilers themselves, at a pinned
commit. The C++ checker is zig's clang (LLVM 22.1.8, as in zig 0.17.1) with
zig's own options for wasm32-wasi C++ (`-std=c++20`, no exceptions, no
RTTI), less the code generator, so it reports zig's errors word for word.
Aro is the one checker that is not the corresponding compiler: zig compiles
C with clang, so on GCC and clang extensions the two can rarely disagree.

The C++ checker carries a fixed set of standard headers
(`clang/headers.txt`: `<array>`, `<cstdint>`, `<numeric>`, `<algorithm>`,
`<span>`, `<type_traits>`, `<cmath>`, `<limits>`, `<optional>`, `<utility>`,
`<bit>`, `<cstring>`) and every header they pull in, 818 files served from
memory; any other standard header is "not found". A check takes about
20 ms for a file without standard headers and under 2 s with them, almost
all of it parsing libc++. `js/src/cpp.js` therefore keeps a preamble, as
clangd does: the file's leading `#include <...>` lines are precompiled
once (`check --make-pch`) and reused while they stay the same, so a check
after the first takes about 100 ms. A missing header is still reported
on its line.

## What is here

- **`wasmplc-build/`** - the build: a project's Structured Text (through
  iecf or matiec), Python tasks or C made a WasmPLC program, and its
  native code. One program, `wasmplc-build`: an engineering server runs it
  natively, a browser runs it as WebAssembly (`build.sh` builds that).
  With it the C it compiles beside a program, MicroPython's port (`mpy/`),
  the examples and `plctest.py`. Its own book: `wasmplc-build/README.md`,
  `IECF.md`, `PYTHON.md`, `MATIEC.md`, `WAMRC.md`.
- **`modkit/`** - the module kit the build compiles with: the one way zig
  is called (`wasm_cc`, which pins zig's version), a program's custom
  sections, the process-image layout, and the `libm` and `printf` a program
  without a C library links.
- **`wasm-tool/`** - the runner of the compilers built to WebAssembly, for
  a server: `zig`, `iecf`, `mpy-cross` and `wasm-opt` there are links to it.
- **`iecf/`, `micropython/`, `aro/`, `clang/`, `wamrc/`, `rust/`** - each
  compiler built to WebAssembly; **`js/`** - what a browser loads them with.

The first three were the engineering server's (`toolchain/`, `wasm-tool/`)
and wasmplc-core's (`modkit/`) until 2026-12-26: this repository built
`wasmplc-build` from their checkouts at commits `pins.json` named, while
the server's package needed this repository's build. The build is from
this repository alone now, but for one line it reads: WAMR's pin, which is
wasmplc-core's (`deps.txt` - the WAMR every runtime is built from is the one
`wamrc` compiles for; `tools/wamr-pin.mjs`). Its tests need more: they run what they build on the Linux
runtime's scan engine (`wasmplc-runtime-linux/build.sh`) and read the
server's catalog (`wasmplc-server` beside this repository, or
`WASMPLC_SERVER_DIR`). `cargo test` at the root runs the three crates'
tests (a workspace; `iecf/` is one of its own, which loads only with the
iecf checkout linked).

## Identity

Every checker carries the compiler it corresponds to in a
`checker.identity` custom section, readable from the compiled module
without running it:

```json
{"compiler": "micropython", "version": "1.29.0-preview.673", "commit": "06bcfd5b7"}
```

`identity.js` compares it with another toolchain's identity in the same
form: they match when the compiler and version are the same, and the commit
too when both have one (a short hash matches the full one). `commit` is
left out where the compiler has no commit of its own (zig 0.17.1).

## Cached in the browser

`loadChecker` downloads a checker on first use and keeps it in the
browser's Cache Storage. Its file name carries its content hash
(`micropython-f103c435876a.wasm`), so it can be served immutable; a new
version replaces the old one, and a checker unused for 90 days is dropped.

## The build

wasmplc-build, compiled for WASI, with the tools it runs. Where it would
start a tool, it calls the host (the `wasmplc_host` import), and
`js/src/build.js` runs that tool's WebAssembly build on the same files,
kept in memory:

| Tool | WebAssembly build | Size |
|---|---|---:|
| `wasmplc-build` | wasmplc-build, for wasm32-wasip1 | 4.9 MB |
| `iecf` | iecf's command-line compiler, for wasm32-wasip1 | 3.7 MB |
| `mpy-cross` | MicroPython's compiler, whole (`micropython/build.sh`) | 330 KB |
| `zig cc` | `clang/cc.wasm`: clang with the WebAssembly code generator, and lld's wasm linker | 41 MB (14.6 MB gzipped) |
| `wamrc` | WAMR's ahead-of-time compiler, `.wasm` to a controller's own machine code (`wamrc/build.sh`, on WasmPLC's fork of LLVM) | 38 MB (13 MB gzipped) |
| `wasm-opt` | `binaryen.js`, Binaryen's own library for the browser (`js/src/wasm-opt.js` gives it the command's calls) | 13.5 MB (2.6 MB gzipped) |

`cc.wasm` does not reimplement zig: for each call wasmplc-build makes
(`clang/gen-cc.mjs`'s profiles, six), it runs the compile or link zig itself
runs, taken from `zig cc -###`, with zig's headers and C runtime. One
profile is C++ as `zig c++` compiles it for wasm32-wasi (`cc c++ ...`: no
exceptions, no RTTI), with the C++ checker's standard headers. Objects
and programs come out byte for byte as zig's (`test/cc.mjs`).

An `.aot` file made here is the native `wamrc`'s to the byte
(`test/aot.mjs`). There is none for the target `host`: a browser has no such
machine.

**An engineering server runs the same files** in Wasmtime, as its own
fallback: `dist/server-tools/` is the compilers laid out for it
(`tools/server-tools.mjs`), with `wasm-opt.wasm` (`tools/wasm-opt.sh`) in
place of `binaryen.js`, which needs a page or Node. Everything here that
throws does so in Wasm 3.0's form (`exnref`), the only one Wasmtime runs.

**A program is the native build's to the byte**, Structured Text and
MicroPython (`test/program.mjs`), when both are given the same
`SOURCE_DATE_EPOCH`: the time a program says it was built is the one thing
in it that is not the same for the same source. `build(..., { env: {
SOURCE_DATE_EPOCH: "1767225600" } })` sets it.

A MicroPython program is built with MicroPython's setjmp/longjmp as
WebAssembly exceptions, as wasmplc-build builds every program with Python
tasks, and optimized by Binaryen's `-Os`. The exceptions are in Wasm 3.0's
form (`try_table`, `exnref`) by default since 2026-12-22, and in the legacy
form (`try`, `delegate`) for a project that says `"exceptions": "legacy"`
or is built with `--exceptions legacy`: `cc.wasm` has a compile profile for
each, and `wasm-opt.js` enables reference types for the first, as
wasmplc-build asks. Node 22 runs Wasm 3.0 exceptions only with
`--experimental-wasm-exnref` (Node 24 without), so the tests that run a
program pass it. Binaryen is the one tool not
built here: `tools/binaryen.sh` takes `binaryen.js` from Binaryen's npm
package, at the version and the SHA-512 in `pins.json`. A page needs it only
for a program with Python tasks or a debug build.

Three packs hold the files the tools read (`tools/pack.mjs`):

- `sysroot`: zig's portable C headers, the C++ checker's standard headers
  and the C runtime zig links (`/zig`)
- `sources`: the C wasmplc-build compiles beside a program, with the
  embedded MicroPython (`/src`)
- `objects`: the MicroPython VM and libm, compiled (`tools/prebuild.mjs`
  runs the build once and keeps what it kept), so a first build compiles
  only the program: about half a second for a MicroPython program

A WasmPLC server gives its Workbench these files to build with on the
user's computer. `tools/toolchain-files.mjs <server tools>
<wasmplc-build.wasm> <server dir> <core dir> <out>` makes the folder it
gives them from: each file named by its content, with a `manifest.json`.

## Building

```sh
./build.sh          # -> dist/<name>-<hash>.wasm|.pack, dist/manifest.json
node test/run.mjs   # each checker against its native compiler
ZIG=... node --experimental-wasm-exnref test/cc.mjs target/checkers/cpp/cc.wasm target/checkers/cpp/rt
                    # cc.wasm against zig cc
WASMPLC_BUILD=<native wasmplc-build> node test/program.mjs target/checkers/build target/checkers/build/binaryen.js
                    # whole programs against the native build's
```

`build.sh` also runs `tools/prebuild.mjs`, which builds a Structured Text
and a MicroPython program in Node and runs them.

`pins.json` holds the commits and versions. `build.sh` refuses a checkout
at another commit or with uncommitted changes:

- `IECF_DIR`: the iecf checkout (default `../iecf`), linked as `.iecf`
- `MPY_DIR`: the MicroPython checkout (default `../micropython`)
- `LLVM_DIR`: the llvm-project checkout (default `../llvm-project`, a
  sparse clone of `llvm/`, `clang/`, `lld/`, `cmake/` and `third-party/`
  is enough); `clang/build.sh` applies `clang/wasi.patch`, YoWASP's patch for
  LLVM on WASI, and `build.sh` accepts that one change
- `SERVER_DIR`, `CORE_DIR`: the wasmplc-server and wasmplc-core checkouts
  (default `../wasmplc-server`, `../wasmplc-core`): wasmplc-build's source
  and the C it compiles
- `ZIG`: the pinned zig (default `../wasmplc-server/dist/zig-<version>-host`)

`UNPINNED=1` builds from the checkouts as they are, for development.

`iecf/build.sh <dir>` builds iecf's checker alone, in seconds, from any
iecf commit (`IECF_DIR`): what wasmplc-server's package ships beside the
iecf it is built from.

Needs Rust with the `wasm32-unknown-unknown` and `wasm32-wasip1` targets, make and a C compiler
(MicroPython's generated headers), CMake and Ninja (LLVM), Node 22, and
optionally `wasm-opt`. `clang/build.sh` downloads wasi-sdk (pinned) and
keeps its work in `clang/build`; the first C++ build compiles clang's front
end and takes a while, later ones relink only.

The tests compare each checker with its native compiler: `iecf --version`
and iecf's protocol tests; the native mpy-cross at the same commit, error by
error and line by line; zig's version, and `zig cc` on the programs Aro
accepts; `zig c++` on the same C++ programs, error by error; the native `wamrc` at
the same commit, file by file (`test/aot.mjs`).

## Rust: `rust/`

rustc for wasm32-wasip1-threads, with LLVM's WebAssembly code generator, and
the Rust libraries a `no_std` program for wasm32-unknown-unknown links
(`rust/build.sh`, at the `rust` pin in `pins.json`):

| File | What | Size |
|---|---|---:|
| `rustc` | rustc 1.99.1, the compiler's binary (`rust/driver/`) | 89 MB (24.8 MB gzipped) |
| `rust` | a pack of `core` and `compiler_builtins`, at `lib/rustlib/`, as rustc's sysroot `/` has them | 50 MB (15.0 MB gzipped) |

The libraries are built for the WebAssembly features of the C a program is
compiled from (`-Ctarget-cpu=mvp` with bulk-memory, sign-ext,
mutable-globals, nontrapping-fptoint and multivalue; no reference-types), so
a Rust program and its C glue link as one. A program is compiled with the
same `-C` options.

rustc runs on the threads host in `js/src/wasi.js` (`runWasiThreads`: every
thread a worker over one shared memory, so a page needs cross-origin
isolation for SharedArrayBuffer), with its sysroot at `/`: `bin/rustc` a
symbolic link that `argv[0]` names, `lib/rustlib/` from the pack, and
`RUSTC_ICE=0`. The Rust checkout is built unchanged, with
`rust/bootstrap.toml` passed to `./x`. `test/rustc.mjs` compiles a program
with the shipped files to a static library whose object is byte for byte
the native stage-1 rustc's, then links it with `cc.wasm` and runs it.

## JavaScript: `js/`

`@wasmplc/toolchain`, plain JavaScript modules with no dependencies:

```js
import { loadChecker } from "@wasmplc/toolchain";
const manifest = await (await fetch("/checkers/manifest.json")).json();
const checker = await loadChecker(manifest, "micropython", { base: "/checkers/", server });
checker?.check({ "main.py": text }); // [{ file, line, column, severity, message }]
```

And the build:

```js
import { build, newFs, addPack } from "@wasmplc/toolchain/build";
const fs = newFs();
for (const pack of [sysroot, sources, objects]) addPack(fs, pack); // Uint8Arrays
fs.files.set("work/main.st", new TextEncoder().encode(source));
const { code, stdout } = build(tools, fs, ["st", "/work/main.st", "-o", "/work/main.wasm"]);
fs.files.get("work/main.wasm");
```

`tools` holds the compiled modules (`WebAssembly.Module`): `build`, `cc`,
`iecf` and `mpyCross`, and `binaryen`, the default export of the release's
`binaryen-<hash>.js` (`(await import(url)).default`).

`loadChecker` goes through the cache and returns null when the checker does
not match `server`, the identity of the toolchain it should correspond to.
The parts are usable alone: `cache.js`, `identity.js`, `wasi.js` (the little
of WASI the command-line tools ask for, from memory), `iecf.js`,
`micropython.js`, `c.js`, `cpp.js` and `build.js`.
