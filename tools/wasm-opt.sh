#!/bin/sh
# wasm-opt, Binaryen's command, built to WebAssembly for WASI: what an
# engineering server runs (wasmplc-server's wasm-tool/). The browser runs the
# same Binaryen as its own library, binaryen.js (tools/binaryen.sh), which
# needs a page or Node around it.
#
#   tools/wasm-opt.sh <out.wasm>
#
#   BINARYEN_DIR   the binaryen checkout (default ../binaryen), at pins.json's
#                  revision, unchanged (UNPINNED=1: as it is)
#   ZIG            the pinned zig, whose lib/ has the sources of the C++
#                  exceptions
#
# Binaryen THROWS as it optimizes (Precompute.cpp ends an evaluation so), and
# wasi-sdk's libraries leave exceptions out: the part of libc++abi and of
# libunwind that throws and catches is built here, from the sources in zig's
# lib/. In Wasm 3.0's form (exnref), as everything here: Wasmtime runs no other.
set -e
HERE=$(cd "$(dirname "$0")/.." && pwd)
: "${ZIG:?the pinned zig}"
OUT=$(cd "$(dirname "$1")" && pwd)/$(basename "$1")
SRC=$(cd "${BINARYEN_DIR:-$HERE/../binaryen}" && pwd)
pin() { node -e "console.log(require('$HERE/pins.json')$1)"; }
SDK=$HERE/clang/build/sdk/wasi-sdk-$(pin '["wasi-sdk"].version')-x86_64-linux
[ -x "$SDK/bin/clang++" ] || { echo "wasm-opt: no wasi-sdk at $SDK - clang/build.sh fetches it"; exit 1; }
if [ "$UNPINNED" != 1 ]; then
  [ "$(git -C "$SRC" rev-parse HEAD)" = "$(pin .binaryen.revision)" ] && [ -z "$(git -C "$SRC" status --porcelain --untracked-files=no)" ] \
    || { echo "wasm-opt: $SRC is not at the revision pins.json names, unchanged"; exit 1; }
fi
# Its folder is the revision's, so a stopped build goes on where it was and
# another revision starts afresh.
B=$HERE/target/wasm-opt-$(git -C "$SRC" rev-parse --short=12 HEAD)
mkdir -p "$B/eh" "$B/src"
# A copy: Binaryen's build asks for folders its tests' submodules have.
git -C "$SRC" archive HEAD | tar x -C "$B/src"
mkdir -p "$B/src/test/lit" && : > "$B/src/test/lit/CMakeLists.txt"

EH="-fwasm-exceptions -mllvm -wasm-use-legacy-eh=false"
L=$(dirname "$(readlink -f "$ZIG")")/lib
for f in cxa_exception cxa_personality cxa_exception_storage fallback_malloc; do
  "$SDK/bin/clang++" --target=wasm32-wasip1 -O2 -DNDEBUG -std=c++23 $EH -D_LIBCXXABI_BUILDING_LIBRARY -D_LIBCPP_BUILDING_LIBRARY \
    -D_LIBCXXABI_HAS_NO_THREADS -DLIBCXXABI_NON_DEMANGLING_TERMINATE -I"$L/libcxxabi/include" -I"$L/libcxxabi/src" \
    -I"$L/libcxx" -I"$L/libcxx/src" -I"$L/libunwind/include" -c "$L/libcxxabi/src/$f.cpp" -o "$B/eh/$f.o"
done
"$SDK/bin/clang" --target=wasm32-wasip1 -O2 -DNDEBUG $EH -D_LIBUNWIND_HAS_NO_THREADS -D_LIBUNWIND_HIDE_SYMBOLS -fdeclspec \
  -I"$L/libunwind/include" -I"$L/libunwind/src" -c "$L/libunwind/src/Unwind-wasm.c" -o "$B/eh/unwind.o"

cmake -G Ninja -Wno-dev -S "$B/src" -B "$B/build" -DCMAKE_TOOLCHAIN_FILE="$SDK/share/cmake/wasi-sdk-p1.cmake" \
  -DCMAKE_BUILD_TYPE=Release -DBUILD_TESTS=OFF -DENABLE_WERROR=OFF -DBUILD_SHARED_LIBS=OFF \
  "-DCMAKE_CXX_FLAGS=$EH -ffile-prefix-map=$B/src=/binaryen -D_WASI_EMULATED_PROCESS_CLOCKS -D_WASI_EMULATED_SIGNAL -D_WASI_EMULATED_MMAN" \
  "-DCMAKE_EXE_LINKER_FLAGS=$(echo "$B"/eh/*.o) --no-wasm-opt -lwasi-emulated-process-clocks -lwasi-emulated-signal -lwasi-emulated-mman -Wl,-z,stack-size=8388608,--stack-first" >/dev/null
ninja -C "$B/build" wasm-opt
cp "$B/build/bin/wasm-opt" "$OUT"
