# wasmplc-live-check

WasmPLC's live check: the checkers that run in the browser while a PLC program is typed, one per
language, so an error shows on its line before Build is pressed. The
Workbench and the playground on wasmplc.com use them.

| Language | Checker | Its compiler, as the build's | Size |
|---|---|---|---:|
| Structured Text (and LD, FBD, SFC through it) | iecf's check (`iecf/`) | iecf, same version and commit | 1.9 MB |
| MicroPython | MicroPython's own compiler, check only (`micropython/`) | MicroPython, same commit | 165 KB |
| C | Aro, the C front end inside zig (`aro/`) | zig, same version | 1.6 MB |

Each is a WebAssembly file that checks and produces nothing else; the build
runs on the engineering server and stays the judge. iecf and MicroPython
are the compilers the build uses, at the same commit. Aro is the one
checker that is not: the build compiles C with zig's clang, so on GCC and
clang extensions the two can rarely disagree.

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
- `ZIG`: the pinned zig (default wasmplc-server's `dist/zig-<version>-host`)

Needs Rust with the `wasm32-unknown-unknown` target, make and a C compiler
(MicroPython's generated headers), Node 22, and optionally `wasm-opt`.

The tests compare each checker with the build's own tool: `iecf --version`
and iecf's protocol tests; the native mpy-cross at the same commit, error by
error and line by line; zig's version, and `zig cc` on the programs Aro
accepts.

## In the page: `js/`

`@wasmplc/live-check`, plain JavaScript modules with no dependencies:

```js
import { loadChecker } from "@wasmplc/live-check";
const manifest = await (await fetch("/checkers/manifest.json")).json();
const checker = await loadChecker(manifest, "micropython", { base: "/checkers/", server });
checker?.check({ "main.py": text }); // [{ file, line, column, severity, message }]
```

`loadChecker` goes through the cache and returns null when the checker does
not match `server` (the server's identity for that language). The parts are
usable alone: `cache.js`, `identity.js`, `wasi.js` (the little of WASI the
command-line checkers ask for, from memory), `iecf.js`, `micropython.js` and
`c.js`.
