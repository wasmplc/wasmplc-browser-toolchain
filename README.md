# wasmplc-browser-toolchain

WasmPLC's toolchain in the browser. Today it holds the live check: the checkers that run in the
browser while a PLC program is typed, one per language, so an error shows on its line before
Build is pressed. Next come the builders, so the playground can build a program with no
server. The Workbench and the playground on wasmplc.com use them.

| Language | Checker | Its compiler, as the build's | Size |
|---|---|---|---:|
| Structured Text (and LD, FBD, SFC through it) | iecf's check (`iecf/`) | iecf, same version and commit | 1.9 MB |
| MicroPython | MicroPython's own compiler, check only (`micropython/`) | MicroPython, same commit | 165 KB |
| C | Aro, the C front end inside zig (`aro/`) | zig, same version | 1.6 MB |
| C++ | clang's front end, at the LLVM release inside zig (`clang/`) | zig, same version | 21 MB (6.4 MB gzipped) |

Each is a WebAssembly file that checks and produces nothing else; the build
runs on the engineering server and stays the judge. iecf and MicroPython
are the compilers the build uses, at the same commit. The C++ checker is
the build's clang (LLVM 22.1.8, as in zig 0.17.1) with zig's own options for
wasm32-wasi C++ (`-std=c++20`, no exceptions, no RTTI), less the code
generator, so it reports the build's errors word for word. Aro is the one
checker that is not the build's compiler: the build compiles C with zig's
clang, so on GCC and clang extensions the two can rarely disagree.

The C++ checker carries the standard headers a PLC program may include
(`clang/headers.txt`: `<array>`, `<cstdint>`, `<numeric>`, `<algorithm>`,
`<span>`, `<type_traits>`, `<cmath>`, `<limits>`, `<optional>`, `<utility>`,
`<bit>`, `<cstring>`) and every header they pull in, 818 files served from
memory; any other standard header is "not found". A check takes about
20 ms for a file without standard headers and under 2 s with them, almost
all of it parsing libc++.

## Identity: matching the server

Every checker carries the compiler it is in a `checker.identity` custom
section, readable from the compiled module without running it:

```json
{"compiler": "micropython", "version": "1.29.0-preview.673", "commit": "06bcfd5b7"}
```

The engineering server reports the same for each language
(`GET /toolchain`). A checker is used only when the two match: the same
compiler and version, and the same commit when both sides have one (a short
hash matches the full one). `commit` is left out where the compiler has no
commit of its own (zig 0.17.1).

## Kept on the visitor's machine

A checker is downloaded on first use of its language and kept in the
browser's Cache Storage. Its file name carries its content hash
(`micropython-f103c435876a.wasm`), so it is served immutable and never asked
about again; a new version replaces the old one, and a checker unused for
90 days is dropped.

## Building

```sh
./build.sh          # -> dist/<name>-<hash>.wasm, dist/manifest.json
node test/run.mjs   # each checker against its build compiler
```

`pins.json` holds the commits and versions, the same as the build's
(`wasmplc/west.yml`, wasmplc-server's zig). `build.sh` refuses a checkout at
another commit or with uncommitted changes:

- `IECF_DIR`: the iecf checkout (default `../iecf`), linked as `.iecf`
- `MPY_DIR`: the MicroPython checkout (default `../micropython`)
- `LLVM_DIR`: the llvm-project checkout (default `../llvm-project`, a
  sparse clone of `llvm/`, `clang/`, `cmake/` and `third-party/` is
  enough); `clang/build.sh` applies `clang/wasi.patch`, YoWASP's patch for
  LLVM on WASI, and `build.sh` accepts that one change
- `ZIG`: the pinned zig (default wasmplc-server's `dist/zig-<version>-host`)

Needs Rust with the `wasm32-unknown-unknown` target, make and a C compiler
(MicroPython's generated headers), CMake and Ninja (LLVM), Node 22, and
optionally `wasm-opt`. `clang/build.sh` downloads wasi-sdk (pinned) and
keeps its work in `clang/build`; the first C++ build compiles clang's front
end and takes a while, later ones relink only.

The tests compare each checker with the build's own tool: `iecf --version`
and iecf's protocol tests; the native mpy-cross at the same commit, error by
error and line by line; zig's version, and `zig cc` on the programs Aro
accepts; `zig c++` on the same C++ programs, error by error.

## In the page: `js/`

`@wasmplc/browser-toolchain`, plain JavaScript modules with no dependencies:

```js
import { loadChecker } from "@wasmplc/browser-toolchain";
const manifest = await (await fetch("/checkers/manifest.json")).json();
const checker = await loadChecker(manifest, "micropython", { base: "/checkers/", server });
checker?.check({ "main.py": text }); // [{ file, line, column, severity, message }]
```

`loadChecker` goes through the cache and returns null when the checker does
not match `server` (the server's identity for that language). The parts are
usable alone: `cache.js`, `identity.js`, `wasi.js` (the little of WASI the
command-line checkers ask for, from memory), `iecf.js`, `micropython.js`,
`c.js` and `cpp.js`.
