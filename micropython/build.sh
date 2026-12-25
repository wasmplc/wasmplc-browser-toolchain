#!/bin/sh
# MicroPython's checker: MicroPython's own compiler (the parser and
# compiler of mpy-cross, at the commit in pins.json) built to WebAssembly
# as a checker only. It compiles one file exactly as the build's mpy-cross
# does and writes nothing: exit 0 when it compiles, 1 with MicroPython's
# error (file, line, message) on stderr.
#
#   micropython/build.sh OUT     -> OUT/checker.wasm, OUT/identity.json,
#                                   OUT/mpy-cross.wasm (the whole mpy-cross,
#                                   for the build in the browser and on the
#                                   server, exnref),
#                                   OUT/mpy-cross-legacy.wasm (the same, in
#                                   the legacy exception form, for a browser
#                                   without exnref),
#                                   OUT/native/mpy-cross (the build's tool,
#                                   for the tests)
#   MPY_DIR  the MicroPython checkout, at the pinned commit (read only)
#   ZIG      the pinned zig
#
# Left out of mpy-cross, as no program built here runs native code: the native-code emitters (x64, x86, ARM, Xtensa, RISC-V, for
# @micropython.native and @micropython.viper, which therefore stay errors)
# and the .mpy writer. Both take 416 KB to 166 KB.
#
# Two choices for a checker that compiles one file per fresh instance:
# - setjmp/longjmp (MicroPython's exceptions) are wasm exceptions, compiled
#   in the LEGACY form (try/catch/delegate), which every browser with
#   exceptions runs - Safari from 15.2, where Wasm 3.0's exnref came only in
#   18.4, and an iPhone on iOS 17 could build nothing (2026-12-24). The
#   checker stays in it. mpy-cross is ALSO made in the exnref form from it,
#   by wasm-opt --emit-exnref: the only form Wasmtime runs (the engineering
#   server, tools/server-tools.mjs), and what a browser that has exnref is
#   given (the Workbench's build.ts asks the browser). c_longjmp_tag.s
#   defines the tag zig's libc leaves undefined;
# - the collector never frees (gccollect_wasm.c): a stack scan cannot see
#   pointers held in Wasm locals, and a program that outgrows the heap is a
#   clean MemoryError.
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
. "$HERE/../tools/wasm-features.sh"
WASM_OPT="$HERE/../tools/wasm-opt-pinned.sh"
FEATURES="$WASM_FEATURES_GENERIC --enable-exception-handling"
OUT=$(mkdir -p "$1" && cd "$1" && pwd)
: "${MPY_DIR:?the MicroPython checkout}" "${ZIG:?the pinned zig}"

# The native mpy-cross first, into OUT: its generated headers (qstrs,
# version, root pointers) do not depend on the CPU, and its objects name
# the sources to build.
make -s -C "$MPY_DIR/mpy-cross" BUILD="$OUT/native" PROG=mpy-cross -j"$(nproc)" >/dev/null

mkdir -p "$OUT/cfg" "$OUT/obj"
sed -E 's/^#define (MICROPY_EMIT_(X64|X86|THUMB|INLINE_THUMB|ARM|XTENSA|INLINE_XTENSA|XTENSAWIN|RV32|INLINE_RV32|NATIVE_DEBUG)) +\(1\)/#define \1 (0)/' \
  "$MPY_DIR/mpy-cross/mpconfigport.h" > "$OUT/cfg/mpconfigport.h"
grep -q '^#define MICROPY_EMIT_X64 (0)' "$OUT/cfg/mpconfigport.h" || { echo "mpconfigport.h changed: the emitters were not switched off"; exit 1; }

FLAGS="-target wasm32-wasi -mcpu=generic+exception_handling -Os -mllvm -wasm-enable-sjlj -mllvm -wasm-use-legacy-eh=true"
CFLAGS="$FLAGS -std=gnu99 -DNDEBUG -DMICROPY_PERSISTENT_CODE_SAVE_FILE=1 -fdata-sections -ffunction-sections -Wno-everything
  -I$OUT/cfg -I$MPY_DIR/mpy-cross -I$OUT/native -I$MPY_DIR"
for o in "$OUT"/native/py/*.o; do
  n=$(basename "${o%.o}")
  "$ZIG" cc $CFLAGS -c "$MPY_DIR/py/$n.c" -o "$OUT/obj/$n.o" &
done
wait
"$ZIG" cc $CFLAGS -c "$HERE/check.c" -o "$OUT/obj/check_main.o"
"$ZIG" cc $CFLAGS -c "$HERE/gccollect_wasm.c" -o "$OUT/obj/gccollect_wasm.o"
"$ZIG" cc -target wasm32-wasi -mcpu=generic+exception_handling -c "$HERE/c_longjmp_tag.s" -o "$OUT/obj/c_longjmp_tag.o"
"$ZIG" cc $FLAGS "$OUT"/obj/*.o -o "$OUT/checker.wasm" -Wl,--gc-sections -Wl,--strip-all -lm
"$WASM_OPT" -Oz $FEATURES "$OUT/checker.wasm" -o "$OUT/checker.wasm"

# The whole mpy-cross, for the build in the browser (js/src/build.js): its
# own main.c and configuration, every emitter and the .mpy writer, with the
# checker's two choices above. WASI is none of the systems mpy-cross
# writes files on by default: MICROPY_PERSISTENT_CODE_SAVE_FILE says it does.
mkdir -p "$OUT/full"
FULL="$FLAGS -std=gnu99 -DNDEBUG -DMICROPY_PERSISTENT_CODE_SAVE_FILE=1 -Wno-everything -I$MPY_DIR/mpy-cross -I$OUT/native -I$MPY_DIR"
for o in "$OUT"/native/py/*.o; do
  n=$(basename "${o%.o}")
  "$ZIG" cc $FULL -c "$MPY_DIR/py/$n.c" -o "$OUT/full/$n.o" &
done
wait
"$ZIG" cc $FULL -c "$MPY_DIR/mpy-cross/main.c" -o "$OUT/full/main.o"
cp "$OUT/obj/gccollect_wasm.o" "$OUT/obj/c_longjmp_tag.o" "$OUT/full/"
"$ZIG" cc $FLAGS "$OUT"/full/*.o -o "$OUT/mpy-cross-legacy.wasm" -Wl,--strip-all -lm
"$WASM_OPT" -Oz $FEATURES "$OUT/mpy-cross-legacy.wasm" -o "$OUT/mpy-cross-legacy.wasm"
"$WASM_OPT" $FEATURES --emit-exnref "$OUT/mpy-cross-legacy.wasm" -o "$OUT/mpy-cross.wasm"

# The compiler it is: MicroPython's version and commit, as the build's
# `mpy-cross --version` gives them (v1.29.0-preview.673.g06bcfd5b74).
tag=$(sed -n 's/^#define MICROPY_GIT_TAG "\(.*\)"$/\1/p' "$OUT/native/genhdr/mpversion.h")
hash=$(sed -n 's/^#define MICROPY_GIT_HASH "\(.*\)"$/\1/p' "$OUT/native/genhdr/mpversion.h")
version=$(echo "$tag" | sed -E 's/^v//; s/\.g[0-9a-f]+(-dirty)?$//')
printf '{"compiler":"micropython","version":"%s","commit":"%s"}\n' "$version" "$hash" > "$OUT/identity.json"
