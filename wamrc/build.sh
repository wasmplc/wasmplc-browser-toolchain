#!/bin/sh
# wamrc, WAMR's ahead-of-time compiler (.wasm to the controller's own
# machine code, .aot), built to WebAssembly: one file for the browser and
# for every engineering server (wasmplc-server's wasmplc-toolchain/wasmplc-build/WAMRC.md).
#
#   wamrc/build.sh <out>    writes <out>/wamrc.wasm and <out>/identity.json
#
#   WAMR_DIR   the wasm-micro-runtime checkout (default
#              ../wasm-micro-runtime), at the revision wasmplc-core pins
#              (its deps.txt: the WAMR every runtime is built from, so
#              the WAMR this wamrc compiles for); UNPINNED=1
#              takes it as it is
#
# Its LLVM is WasmPLC's fork, not the llvm-project checkout clang/ builds:
# the same release, with the Xtensa backend and its fix (WAMRC.md, "Why a
# fork of LLVM"). It is fetched at its pin into wamrc/build, which also keeps
# the table generator for this machine and LLVM's libraries. The first run
# takes a while (half an hour on 16 cores); later ones only link.
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
OUT=$(mkdir -p "$1" && cd "$1" && pwd)
WAMR_DIR=$(cd "${WAMR_DIR:-$HERE/../../wasm-micro-runtime}" && pwd)
pin() { node -e "console.log(require('$HERE/../pins.json')$1)"; }
B=$HERE/build
mkdir -p "$B"

if [ "$UNPINNED" != 1 ]; then
  [ "$(git -C "$WAMR_DIR" rev-parse HEAD)" = "$(node "$HERE/../tools/wamr-pin.mjs" revision)" ] \
    && [ -z "$(git -C "$WAMR_DIR" status --porcelain --untracked-files=no)" ] \
    || { echo "wamrc: $WAMR_DIR is not at the revision wasmplc-core's deps.txt pins ($(node "$HERE/../tools/wamr-pin.mjs" tag)), unchanged"; exit 1; }
fi

# wasi-sdk, clang/'s when it has it.
SDK_VERSION=$(pin '["wasi-sdk"].version')
SDK=$HERE/../clang/build/sdk/wasi-sdk-$SDK_VERSION-x86_64-linux
if [ ! -x "$SDK/bin/clang++" ]; then
  mkdir -p "$HERE/../clang/build/sdk"
  curl -sSfL "https://github.com/WebAssembly/wasi-sdk/releases/download/wasi-sdk-${SDK_VERSION%%.*}/wasi-sdk-$SDK_VERSION-x86_64-linux.tar.gz" | tar xzf - -C "$HERE/../clang/build/sdk"
fi
SDK=$(cd "$SDK" && pwd)

# LLVM at its pin, the part wamrc needs, with clang/'s patch for WASI. A new
# pin is a new folder: nothing built from the one before is mixed in.
REVISION=$(pin '["llvm-wamrc"].revision')
L=$B/llvm-$(echo "$REVISION" | cut -c1-12)
if [ ! -f "$L/src/.patched" ]; then
  rm -rf "$L"
  git init -q "$L/src"
  git -C "$L/src" sparse-checkout set llvm cmake third-party libc
  git -C "$L/src" fetch -q --depth 1 --filter=blob:none "$(pin '["llvm-wamrc"].repository')" "$REVISION"
  git -C "$L/src" -c advice.detachedHead=false checkout -q FETCH_HEAD
  git -C "$L/src" apply --include='llvm/*' "$HERE/../clang/wasi.patch"
  touch "$L/src/.patched"
fi

COMMON="-G Ninja -Wno-dev -DCMAKE_BUILD_TYPE=MinSizeRel
  -DLLVM_INCLUDE_TESTS=OFF -DLLVM_INCLUDE_BENCHMARKS=OFF -DLLVM_INCLUDE_EXAMPLES=OFF -DLLVM_INCLUDE_DOCS=OFF
  -DLLVM_ENABLE_ZSTD=OFF -DLLVM_ENABLE_ZLIB=OFF -DLLVM_ENABLE_LIBXML2=OFF -DLLVM_APPEND_VC_REV=OFF"

# The table generator, for this machine.
if [ ! -x "$L/host/bin/llvm-tblgen" ]; then
  cmake -S "$L/src/llvm" -B "$L/host" $COMMON -DLLVM_TARGETS_TO_BUILD= >/dev/null
  ninja -C "$L/host" llvm-tblgen
fi

# The libraries, for WebAssembly. The targets are the controllers' (Xtensa,
# ARM) and the machines a server or a Linux runtime is (AArch64, X86).
# MinSizeRel: built for speed (-O3) it is 12% faster in Wasmtime, 10 MB
# larger, and slower to start in a browser (WAMRC.md).
cat > "$L/wasi.cmake" <<TOOLCHAIN
set(CMAKE_SYSTEM_NAME WASI)
set(CMAKE_SYSTEM_VERSION 1)
set(CMAKE_SYSTEM_PROCESSOR wasm32)
set(CMAKE_C_COMPILER $SDK/bin/clang)
set(CMAKE_C_COMPILER_TARGET wasm32-wasip1)
set(CMAKE_CXX_COMPILER $SDK/bin/clang++)
set(CMAKE_CXX_COMPILER_TARGET wasm32-wasip1)
set(CMAKE_LINKER $SDK/bin/wasm-ld)
set(CMAKE_AR $SDK/bin/ar)
set(CMAKE_RANLIB $SDK/bin/ranlib)
set(CMAKE_FIND_ROOT_PATH_MODE_PROGRAM NEVER)
set(CMAKE_FIND_ROOT_PATH_MODE_LIBRARY ONLY)
set(CMAKE_FIND_ROOT_PATH_MODE_INCLUDE ONLY)
set(CMAKE_FIND_ROOT_PATH_MODE_PACKAGE ONLY)
set(CMAKE_C_FLAGS "--sysroot $SDK/share/wasi-sysroot -mcpu=lime1 -D_WASI_EMULATED_MMAN -ffile-prefix-map=$L=/llvm -ffile-prefix-map=$WAMR_DIR=/wamr")
set(CMAKE_CXX_FLAGS "\${CMAKE_C_FLAGS}")
TOOLCHAIN
if [ ! -f "$L/wasm/build.ninja" ]; then
  cmake -S "$L/src/llvm" -B "$L/wasm" $COMMON -DCMAKE_TOOLCHAIN_FILE="$L/wasi.cmake" \
    "-DLLVM_TARGETS_TO_BUILD=ARM;AArch64;X86" -DLLVM_EXPERIMENTAL_TARGETS_TO_BUILD=Xtensa \
    -DLLVM_NATIVE_TOOL_DIR="$L/host/bin" -DLLVM_TABLEGEN="$L/host/bin/llvm-tblgen" \
    -DLLVM_DEFAULT_TARGET_TRIPLE=wasm32-wasip1 -DLLVM_ENABLE_ASSERTIONS=OFF -DLLVM_ENABLE_THREADS=OFF \
    -DLLVM_ENABLE_PIC=OFF -DLLVM_BUILD_STATIC=ON \
    -DLLVM_INCLUDE_UTILS=OFF -DLLVM_BUILD_UTILS=OFF -DLLVM_INCLUDE_RUNTIMES=OFF -DLLVM_BUILD_TOOLS=OFF \
    -DLLVM_INCLUDE_TOOLS=OFF -DLLVM_ENABLE_PLUGINS=OFF -DLLVM_ENABLE_LIBEDIT=OFF -DLLVM_ENABLE_TERMINFO=OFF \
    -DLLVM_ENABLE_LIBPFM=OFF -DLLVM_ENABLE_BACKTRACES=OFF -DLLVM_ENABLE_CRASH_OVERRIDES=OFF \
    -DLLVM_ENABLE_UNWIND_TABLES=OFF >/dev/null
fi
# Every library but the interpreter of LLVM's own code, which asks for
# signals WASI has not, and which wamrc does not use.
LIBS=$(ninja -C "$L/wasm" -t targets all | sed -n 's|^\(lib/libLLVM[A-Za-z0-9]*\.a\):.*|\1|p' | grep -v '/libLLVMInterpreter\.a$')
ninja -C "$L/wasm" $LIBS

# wamrc. Its own link asks for a system's libraries, so it is linked here.
# Its "host" is 32 bits wide, as X86_32 is; no code of it is x86's.
rm -rf "$B/wamrc"
cmake -G Ninja -Wno-dev -S "$WAMR_DIR/wamr-compiler" -B "$B/wamrc" -DCMAKE_BUILD_TYPE=Release \
  -DCMAKE_TOOLCHAIN_FILE="$L/wasi.cmake" -DWAMR_BUILD_WITH_CUSTOM_LLVM=1 -DCMAKE_FIND_ROOT_PATH_MODE_PACKAGE=BOTH \
  -DLLVM_DIR="$L/wasm/lib/cmake/llvm" -DWAMR_BUILD_PLATFORM=wasi -DWAMR_BUILD_TARGET=X86_32 \
  -DWAMR_BUILD_INVOKE_NATIVE_GENERAL=1 -DWAMR_BUILD_LIBC_WASI=0 -DWAMR_BUILD_LIBC_UVWASI=0 \
  -DWAMR_BUILD_LIB_PTHREAD=0 -DWAMR_BUILD_LIB_WASI_THREADS=0 >/dev/null
ninja -C "$B/wamrc" aotclib vmlib CMakeFiles/wamrc.dir/main.c.obj
"$SDK/bin/clang++" --target=wasm32-wasip1 --sysroot "$SDK/share/wasi-sysroot" -mcpu=lime1 -O2 -fno-exceptions -fno-rtti \
  "$B/wamrc/CMakeFiles/wamrc.dir/main.c.obj" "$B/wamrc/libaotclib.a" "$B/wamrc/libvmlib.a" \
  $(for l in $LIBS; do echo "$L/wasm/$l"; done) -lwasi-emulated-mman -ldl \
  -Wl,--max-memory=4294967296 -Wl,-z,stack-size=8388608,--stack-first -Wl,--strip-all \
  -o "$OUT/wamrc.wasm"
printf '{"compiler":"wamrc","version":"%s","commit":"%s"}\n' "$(node "$HERE/../tools/wamr-pin.mjs" tag | sed 's/^WAMR-//')" \
  "$(git -C "$WAMR_DIR" rev-parse HEAD)" > "$OUT/identity.json"
ls -l "$OUT/wamrc.wasm"
