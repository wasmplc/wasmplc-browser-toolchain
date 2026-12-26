# wamrc - the ahead-of-time compiler

`wamrc` is WAMR's AOT compiler. It turns the portable WebAssembly module a
build makes into native machine code for one particular CPU. This file is
what `MATIEC.md` is for matiec and `IECF.md` for iecf: what it is, why it
is built the way it is, and how to give an engineering server one. The
design reasons are in `wasmplc-runtime-zephyr/spec/zephyr-controller.md`
§6.1 and §7 and in `spec/aot-xtensa.md`. WasmPLC's changes to it are
in `wasmplc-core/spec/wamr-changes.md`.

## Interpreted or AOT: two forms of one program

A build ends with a WebAssembly module, `.wasm`. WAMR, the runtime on every
controller, can run a program in two forms:

| | `.wasm` - portable | `.aot` - ahead of time |
| --- | --- | --- |
| What it is | WebAssembly instructions | native machine code for one CPU |
| How WAMR runs it | interprets it, an instruction at a time, in software | loads it; the CPU runs it directly |
| Runs on | anything: a controller of any CPU, the simulator in the browser | the one CPU it was compiled for |
| Made by | the build, always | `wamrc`, from the `.wasm` |

Measured, the same programs:

| | interpreted | AOT |
| --- | ---: | ---: |
| ESP32-S3, 16-rung ladder, per scan | 1,439 µs | 99 µs |
| ESP32-S3, 64-rung ladder | does not run | runs |
| Pi 4, 64 rungs + 16 timers + float PID, p50 | 25.3 µs | 1.8 µs |

(`zephyr-controller.md` §7; `wasmplc/TODO.md`, "AOT: deliberately not the default".)
On a microcontroller AOT is what makes realistic programs fit at all. On a
Linux controller it buys headroom, not determinism, so there it is not
the default.

## wamrc runs on the engineering server, not on the controller

A microcontroller cannot compile for itself: `wamrc` is built on LLVM,
tens of megabytes. So the native code is made **before** the deploy, by
the engineering server, as the last step of the build:

```
ST / IL / SFC / FBD / LD / Python
        |  matiec or iecf, then C -> wasm32
        v
     .wasm  ----- wamrc --target=xtensa ... ----->  .aot
   (portable)        on the engineering server      (native)
```

The server finds it through `WASMPLC_WAMRC_BIN` (the server's settings
file), else `wamrc` on the PATH (`src/build/aot.rs`, `wamrc_bin()`). **Without
one, nothing fails**: the deploy stages the portable module and says so,

```
artifact: staged the portable module - no wamrc on this engineering server -
set WASMPLC_WAMRC_BIN (wasmplc-runtime-zephyr/spec/zephyr-controller.md §6.1)
```

and the controller runs it interpreted - correct, only slower.

## Which CPUs it compiles for

`wamrc` does half the work itself: it translates the `.wasm` into LLVM's
intermediate code, which belongs to no CPU. LLVM's **backend** for the
chosen target then writes the machine code. So a `wamrc` can compile for
exactly the targets the LLVM it was built against has backends for -
chosen per call with `--target=`, refined with `--cpu=`,
`--cpu-features=` and `--target-abi=` (`wamrc --target=help` lists them).

| Family | `--target=` | Typical hardware | LLVM backend |
| --- | --- | --- | --- |
| Xtensa | `xtensa` | ESP32, ESP32-S2, ESP32-S3 | **WasmPLC's fork only** (experimental) |
| ARM 64-bit | `aarch64v8` | Raspberry Pi 3/4/5 on a 64-bit OS | standard |
| ARM 32-bit | `armv6` ... `armv8a` | Pi on a 32-bit OS, Cortex-A | standard |
| ARM Cortex-M | `thumbv6m`, `thumbv7em`, `thumbv8m.main`, ... | STM32, nRF52/53, RP2040 | standard |
| RISC-V | `riscv32`, `riscv64` | ESP32-C3/C6/H2/P4 | standard |
| x86 | `x86_64`, `i386` | PCs, industrial PCs | standard |
| MIPS | `mips`, `mipsel` | older SoCs | standard |

WasmPLC uses two of them today, with flags pinned in `src/build/aot.rs`'s
`AOT_TARGETS` and tested in `tests/build_functions.rs`:

- **`host`** - the engineering server's own CPU.
- **`esp32s3`** - `--target=xtensa` with execute-in-place and the rest
  (`zephyr-controller.md` §7). The flags are not interchangeable: wrong
  ones give a module that fails only when the controller **loads** it.

Another target is a new entry there, with its flags measured on the
hardware - not a free-form `--target`.

## Why a fork of LLVM

Every architecture in the table but one has its backend in standard
LLVM. **Xtensa** is Cadence/Tensilica's configurable core, which
Espressif licenses for the ESP32, S2 and S3. Its backend is written and
maintained by Espressif in their fork of LLVM - the one their own ESP-IDF
Clang uses - and has been moving upstream piece by piece. LLVM 22.1.8 has
part of it, not enough for an ESP32-S3: every program stopped at "fixup
value must be 4-byte aligned" (2026-12-23). It is still marked
**experimental**: it is built only when asked
(`LLVM_EXPERIMENTAL_TARGETS_TO_BUILD=Xtensa`).

`wamrc` links WasmPLC's fork, `github.com/wasmplc/llvm-project`, branch
`wasmplc/llvmorg-22.1.8`: LLVM 22.1.8, the version zig and the browser's
toolchain have too, and on it

1. **Espressif's Xtensa backend**, from their `esp-22.1.4_20260825`.
   Their changes to what every target shares are left out, so the code
   for the other CPUs is standard LLVM's.
2. **A fix for constants on Xtensa.** LLVM 22 and Espressif's own fork
   load some constants from the place next to theirs once a program's code
   passes 16 KB. Nothing is reported; the program runs with wrong numbers,
   or stops. `tests/aot_xtensa.rs` fails with a `wamrc` that lacks it.

Until 2026-12-23 it was Espressif's fork of LLVM 18
(`xtensa_release_18.1.2`). Measured then, the same `.wasm` from both,
mean scan, with the results equal to the interpreter's:

| | LLVM 18 | LLVM 22 |
| --- | ---: | ---: |
| ESP32-S3 (N16R8), ST | 151 µs | 118-124 µs |
| ESP32-S3 (N16R8), Python | 6.32 ms | 6.24 ms |
| STM32F746G Discovery, ST | 210 µs | 203 µs |
| STM32F746G Discovery, Python | 12.6 ms | 13.35 ms |
| RP2040 (Pico), ST | 3.9 ms | 3.95-4.0 ms |

Why Python is 6% slower on the Discovery is not known yet.

The fork is standard LLVM **plus** Xtensa, so one `wamrc` built against
it covers every row of the table. There is no fork per platform. An
engineering server that never deploys to an Xtensa ESP32 can use a
`wamrc` built against any LLVM WAMR builds with, a distribution's
included; Espressif's RISC-V chips (C3, C6, H2, P4) need no fork either.

What it costs: the fork is a full LLVM build - a 2 GB checkout, about 3 GB
of build tree, around two hours on a desktop and most of a day on a Pi.

## wamrc in WebAssembly: one file for every server

`wamrc` built to WebAssembly is one file for every engineering server, and
for the browser (florin, 2026-12-23). A setting that names a `.wasm`
(`WASMPLC_WAMRC_BIN`, or a `wamrc-*.wasm` in `WASMPLC_WAMRC_DIR`) is run by
`wasmplc-wasm-tool` (`wasm-tool/`), in Wasmtime, from beside
`wasmplc-build`. It is a command like the native one, in the same sandbox,
and sees only its working folder and the folders of the files it is given.

Prepare it once per machine, as whoever may write its folder. The package
has it done already, for every CPU of its architecture (`--prepare-for`, a
runner built with the feature `every-cpu`): as fast as code made for the one
CPU, and no server needs the 1 to 2 GB of memory it takes. By hand:

```sh
wasmplc-wasm-tool --prepare wamrc-<tag>.wasm
```

That keeps its machine code beside it (`.cwasm`, 98 MB). Not prepared, it
works, and makes that code again at each run: seconds on a PC. The code is
never kept in the build cache: builds can write there, and one could leave
code for the next to run.

**It writes the native wamrc's files, byte for byte**: 16 example programs
for five targets, and the five programs run on the N16R8, the F7 and the
Pico (2026-12-23). "This device" (`host`) is the exception by nature: in
WebAssembly there is no CPU to ask, so it compiles for the server's
architecture and not for its exact CPU.

On the PC, the time to compile, best of two:

| Program, target | native | WebAssembly |
| --- | --- | --- |
| small ST, ESP32-S3 | 0.3 s | 0.5 s |
| large ST, ESP32-S3 | 0.6 s | 1.0 s |
| Python, ESP32-S3 | 3.6 s | 5.7 s |
| Python, STM32F7 | 4.6 s | 7.0 s |

WAMR was tried as the runtime in place of Wasmtime: a fifth faster on
Python and no faster on small programs, but preparing it took half an hour
and 6.8 GB, on every release for each CPU. LLVM built for speed (`-O3`)
in place of size gave 12%, for 10 MB more, and a slower start in a browser.

The wasmplc-toolchain repository builds it (`wamrc/build.sh`): WAMR's
`wamr-compiler` with `-DWAMR_BUILD_PLATFORM=wasi`, wasi-sdk 29, and the LLVM
fork built the same way.

## A native wamrc: one per engineering-server CPU

`wamrc` is an ordinary program, so it is built for the machine it runs on
- and that one binary then compiles for every target above:

| Engineering server | Its wamrc | Makes `.aot` for |
| --- | --- | --- |
| PC, x86-64 | built for x86-64 | Xtensa, AArch64, ARM, RISC-V, x86, MIPS |
| Raspberry Pi, aarch64 | built for aarch64 | the same |

The matrix is server CPUs, not controller platforms.

## WasmPLC's wamrc

Build it from WasmPLC's WAMR fork (`wasmplc-core/deps.txt`, fetched by
`wasmplc-core/fetch-deps.sh wamr`). Two of its commits are for `wamrc` on
the ESP32-S3 (`wamr-changes.md`): memory accesses a word at a time instead
of a byte, and bounds checked against constants. A stock `wamrc` works,
with more code and slower scans. Name the binary after the fork's tag
(`wasmplc-core/fetch-deps.sh --version wamr`, less its `WAMR-`), e.g.
`wamrc-2.4.6-wasmplc.3`, so which one a server runs is plain. Not
every tag changes `wamrc`: `wasmplc.2` and `.3` changed only the
runtime (`wamr-changes.md`), so a `wamrc` from `wasmplc.1`
writes the same `.aot` files and need not be rebuilt - the bench Pi's
is still that one. **`wasmplc.6` does change it** and every server's must
be rebuilt: it compiles wasm exceptions, which every Python program
raises (a `wamrc` from before refuses such a program), and it places a
program's hot functions together (`--hot-funcs`). `wasmplc.9` is the first
on LLVM 22.

### On the machine that will run it

WAMR's own script builds the fork's LLVM and `wamrc` natively:

```sh
wasmplc-core/fetch-deps.sh wamr
cd wasmplc-core/wasm-micro-runtime/wamr-compiler
./build_llvm_xtensa.sh                  # WasmPLC's LLVM, up to 2 h on a desktop
mkdir build && cd build && cmake .. && make -j
```

### For a Pi, on an x86-64 PC

A Pi 4 builds LLVM in most of a day. The PC builds the aarch64 binary in
under an hour (16 cores, 6 jobs), in a `debian:trixie` container - Debian 13, the Pi's
own system, so the binary uses the C and C++ libraries the Pi has. Docker
is the only thing it needs on the PC; no root.

```sh
wasmplc-core/fetch-deps.sh wamr
mkdir -p ~/wamrc-aarch64 && cd ~/wamrc-aarch64
git clone --depth 1 --branch wasmplc/llvmorg-22.1.8 \
    https://github.com/wasmplc/llvm-project.git
cp <wasmplc-server>/toolchain/wamrc_cross_aarch64.sh build.sh
docker run --rm -e HOST_UID=$(id -u) -e HOST_GID=$(id -g) \
    -e WAMR_TAG=$(<wasmplc-core>/fetch-deps.sh --version wamr) \
    -v $PWD/llvm-project:/src/llvm:ro \
    -v <wasmplc-core>/wasm-micro-runtime:/src/wamr:ro \
    -v $PWD:/work debian:trixie /work/build.sh
# -> wamrc-<tag>-aarch64, e.g. wamrc-2.4.6-wasmplc.3-aarch64
```

`wamrc_cross_aarch64.sh` uses the flags of WAMR's
`build-scripts/build_llvm.py --platform xtensa`, with Debian's aarch64
cross compiler. LLVM builds its own code generator, `llvm-tblgen`, for
the PC first and uses that while cross-compiling the rest. It runs 6
compiles at a time (`JOBS=` to change): LLVM's largest files take over
1 GB each, and 16 at once in Docker's default 8 GB were killed. A build
cut short resumes where it stopped, and the script refuses to go on if
any backend is missing - Xtensa above all. The result takes its name
from `WAMR_TAG`, and the script stops at once without it.

Done this way for the bench Pi on 2026-12-04: the aarch64 `wamrc` and
the PC's x86-64 one wrote **byte-identical** `.aot` files for the same
module with the `esp32s3` flags.

### Giving it to the server

Copy the binary to the server, then name it in the server's settings
file and restart:

```sh
V=$(<wasmplc-core>/fetch-deps.sh --version wamr); V=${V#WAMR-}   # 2.4.6-wasmplc.3
scp wamrc-$V-aarch64 pi@<pi>:wasmplc-repos/wamrc-bin/wamrc-$V
ssh pi@<pi> "cd wasmplc-repos/wamrc-bin && ln -sf wamrc-$V wamrc"
# then, on the Pi:
echo 'WASMPLC_WAMRC_BIN=/home/pi/wasmplc-repos/wamrc-bin/wamrc' | sudo tee -a /etc/wasmplc/server.env
sudo systemctl restart wasmplc-server
```

Check it on the server with one module and the target a controller
needs:

```sh
wamrc --version                                  # wamrc 2.4.6
wamrc --target=xtensa -o /tmp/t.aot some.wasm    # a .aot, no error
```

The next deploy to an ESP32 then stages the `.aot` and no longer prints
"staged the portable module".

**Check it as the server's user, in a directory that user can't write.**
wamrc writes a temporary `wasm-XXXXXX` in its current directory. The
service runs as `wasmplc`, in a working directory owned by `pi`, so every
compile failed with "make temp file failed" and only "wamrc failed (1)"
reached the Workbench. The check above, run as `pi` in `/tmp`, passed
(bench, 2026-12-04). `wasmplc-build` now runs wamrc in the output's own
directory. Test as `wasmplc`, from a directory it can write, as
`wasmplc-build` does:

```sh
cd /tmp && sudo -u wasmplc /home/pi/wasmplc-repos/wamrc-bin/wamrc --target=xtensa -o t.aot some.wasm
```

The same command from the server's own folder (the Python server's
`server/` on that Pi) fails with "make temp file failed". That is the original error.

On an ESP32-S3 with no PSRAM this matters more than "slower": the
portable module doesn't fit its 84 KB WAMR pool, and the deploy fails
at activation (wasmplc-runtime-esp-idf/README.md, "Second bench run").

## Not yet

- **Nobody should have to build LLVM to deploy a program.** Publishing a
  `wamrc` per server CPU from CI - it is Apache-2.0 with the LLVM
  exception, so it may be shipped - or a Nix package, is open
  (`wasmplc/TODO.md`, "Packaging the host toolchain").
- **AOT targets beyond the S3** (a Cortex-M controller, an ESP32-C6, a
  Linux controller of another CPU than the server's) need their
  `AOT_TARGETS` entry, measured.
