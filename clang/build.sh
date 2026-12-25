#!/bin/sh
# C++'s checker and the browser's zig cc, from the LLVM release inside the
# pinned zig, built to WebAssembly:
# - checker.wasm: clang's front end with only what parsing and type-checking
#   need (no code generator, no driver binary), around check.cpp;
# - cc.wasm: clang with the WebAssembly code generator, and lld's wasm
#   linker, around cc.cpp - zig cc's compiles and links as zig itself runs
#   them (gen-cc.mjs), for the build in the browser; rt/ is the C runtime
#   zig links a program with.
#
#   clang/build.sh <out>    writes <out>/checker.wasm, <out>/identity.json,
#                           <out>/cc.wasm and <out>/rt/
#
#   ZIG        the pinned zig
#   LLVM_DIR   the llvm-project checkout at pins.json's llvm revision (the
#              build applies wasi.patch to it once)
#
# The build keeps its work in clang/build: table generators for this machine
# (build/host), wasi-sdk (build/sdk), the libraries for WebAssembly
# (build/wasm). Later runs only rebuild what changed. The first takes a while.
#
# wasi.patch is YoWASP's patch for LLVM on WASI (github.com/YoWASP/llvm-project,
# branch llvmorg-22.1.0+wasm, by Catherine "whitequark"), less the parts for
# libc++ and the interpreter, which neither builds.
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
. "$HERE/../tools/wasm-features.sh"
WASM_OPT="$HERE/../tools/wasm-opt-pinned.sh"
OUT=$(mkdir -p "$1" && cd "$1" && pwd)
: "${ZIG:?the pinned zig}"
: "${LLVM_DIR:?the llvm-project checkout}"
pin() { node -e "console.log(require('$HERE/../pins.json')$1)"; }
B=$HERE/build
mkdir -p "$B"

# The patch, once.
if ! git -C "$LLVM_DIR" apply -R --check "$HERE/wasi.patch" 2>/dev/null; then
  git -C "$LLVM_DIR" apply "$HERE/wasi.patch"
fi

# wasi-sdk.
SDK_VERSION=$(pin '["wasi-sdk"].version')
SDK=$B/sdk/wasi-sdk-$SDK_VERSION-x86_64-linux
if [ ! -x "$SDK/bin/clang++" ]; then
  mkdir -p "$B/sdk"
  curl -sSfL "https://github.com/WebAssembly/wasi-sdk/releases/download/wasi-sdk-${SDK_VERSION%%.*}/wasi-sdk-$SDK_VERSION-x86_64-linux.tar.gz" | tar xzf - -C "$B/sdk"
fi

# The two links below run with no wasm-opt on PATH. clang, linking for
# WebAssembly at -O, runs a wasm-opt it finds on PATH over the result,
# unasked: the files then depended on whether, and which, wasm-opt the
# building machine had (2026-12-25: tools.env's Binaryen 132 ran -Os on
# cc.wasm before the pinned 131's -Oz). The pinned pass after each link is
# the only one.
NO_WASM_OPT_PATH=$(printf '%s' "$PATH" | tr ':' '\n' | while IFS= read -r d; do
  [ -n "$d" ] && [ ! -x "$d/wasm-opt" ] && printf '%s:' "$d"; done)
NO_WASM_OPT_PATH=${NO_WASM_OPT_PATH%:}

COMMON="-G Ninja -Wno-dev -DCMAKE_BUILD_TYPE=MinSizeRel -DLLVM_ENABLE_PROJECTS=clang;lld -DLLVM_TARGETS_TO_BUILD=WebAssembly
  -DLLVM_INCLUDE_TESTS=OFF -DLLVM_INCLUDE_BENCHMARKS=OFF -DLLVM_INCLUDE_EXAMPLES=OFF -DLLVM_INCLUDE_DOCS=OFF
  -DCLANG_INCLUDE_DOCS=OFF -DCLANG_INCLUDE_TESTS=OFF
  -DLLVM_ENABLE_ZSTD=OFF -DLLVM_ENABLE_ZLIB=OFF -DLLVM_ENABLE_LIBXML2=OFF
  -DLLVM_APPEND_VC_REV=OFF"

# Table generators for this machine.
if [ ! -x "$B/host/bin/clang-tblgen" ]; then
  cmake -S "$LLVM_DIR/llvm" -B "$B/host" $COMMON >/dev/null
  ninja -C "$B/host" llvm-tblgen clang-tblgen
fi

# The libraries, for WebAssembly.
cat > "$B/wasi.cmake" <<EOF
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
set(CMAKE_C_FLAGS "--sysroot $SDK/share/wasi-sysroot -mcpu=lime1 -D_WASI_EMULATED_MMAN -flto")
set(CMAKE_CXX_FLAGS "\${CMAKE_C_FLAGS}")
EOF
if [ ! -f "$B/wasm/build.ninja" ]; then
  cmake -S "$LLVM_DIR/llvm" -B "$B/wasm" $COMMON -DCMAKE_TOOLCHAIN_FILE="$B/wasi.cmake" \
    -DLLVM_NATIVE_TOOL_DIR="$B/host/bin" -DLLVM_TABLEGEN="$B/host/bin/llvm-tblgen" -DCLANG_TABLEGEN="$B/host/bin/clang-tblgen" \
    -DLLVM_DEFAULT_TARGET_TRIPLE=wasm32-wasip1 -DLLVM_ENABLE_ASSERTIONS=OFF -DLLVM_ENABLE_THREADS=OFF \
    -DLLVM_BUILD_SHARED_LIBS=OFF -DLLVM_ENABLE_PIC=OFF -DLLVM_BUILD_STATIC=ON \
    -DLLVM_INCLUDE_UTILS=OFF -DLLVM_BUILD_UTILS=OFF -DLLVM_INCLUDE_RUNTIMES=OFF -DLLVM_BUILD_TOOLS=OFF -DCLANG_BUILD_TOOLS=OFF \
    -DCLANG_ENABLE_ARCMT=OFF -DCLANG_ENABLE_STATIC_ANALYZER=OFF -DCLANG_ENABLE_OBJC_REWRITER=OFF \
    -DCLANG_PLUGIN_SUPPORT=OFF -DLLVM_ENABLE_PLUGINS=OFF -DLLVM_ENABLE_LIBEDIT=OFF -DLLVM_ENABLE_TERMINFO=OFF \
    -DLLVM_ENABLE_LIBPFM=OFF -DLLVM_ENABLE_BACKTRACES=OFF -DLLVM_ENABLE_CRASH_OVERRIDES=OFF -DLLVM_ENABLE_UNWIND_TABLES=OFF >/dev/null
fi
LIBS="clangFrontend clangDriver clangParse clangSema clangSerialization clangAST clangAnalysis clangEdit clangLex
  clangBasic clangAPINotes clangSupport LLVMSupport LLVMOption LLVMTargetParser LLVMFrontendOpenMP LLVMCore
  LLVMBitReader LLVMBitstreamReader LLVMProfileData LLVMDemangle LLVMRemarks LLVMMC LLVMFrontendHLSL
  LLVMWindowsDriver LLVMBinaryFormat LLVMTextAPI LLVMObject LLVMMCParser LLVMIRReader LLVMAsmParser
  LLVMFrontendOffloading LLVMFrontendAtomic clangOptions clangAnalysisLifetimeSafety LLVMFrontendDirective
  LLVMFrontendOpenACC clangASTMatchers"
ninja -C "$B/wasm" $LIBS

# The options and headers zig's clang uses, then the checker.
node "$HERE/gen.mjs" "$ZIG" "$B/gen"
archives=$(for l in $LIBS; do echo "$B/wasm/lib/lib$l.a"; done)
PATH=$NO_WASM_OPT_PATH "$SDK/bin/clang++" --target=wasm32-wasip1 --sysroot "$SDK/share/wasi-sysroot" -mcpu=lime1 -Os -flto \
  -std=c++17 -fno-exceptions -fno-rtti -Wno-c23-extensions \
  -I"$LLVM_DIR/llvm/include" -I"$LLVM_DIR/clang/include" -I"$B/wasm/include" -I"$B/wasm/tools/clang/include" \
  -I"$B/gen" --embed-dir="$B/gen" \
  "$HERE/check.cpp" $archives -lwasi-emulated-mman \
  -Wl,--max-memory=4294967296 -Wl,-z,stack-size=8388608,--stack-first -Wl,--strip-all \
  -o "$OUT/checker.wasm"
# lime1's features and no more: --all-features let Binaryen give cc typed
# function references, which Safari before 18.0 cannot parse
# (tools/wasm-opt-pinned.sh).
"$WASM_OPT" -Oz $WASM_FEATURES_LIME1 "$OUT/checker.wasm" -o "$OUT/checker.wasm"
printf '{"compiler":"zig","version":"%s"}\n' "$("$ZIG" version)" > "$OUT/identity.json"

# zig cc: the code generator and the linker besides, and zig's commands.
ninja -C "$B/wasm" clangCodeGen lldWasm lldCommon LLVMWebAssemblyCodeGen LLVMWebAssemblyAsmParser \
  LLVMWebAssemblyDesc LLVMWebAssemblyInfo LLVMWebAssemblyUtils
rm -rf "$OUT/rt"
node "$HERE/gen-cc.mjs" "$ZIG" "$B/gen-cc"
cp -r "$B/gen-cc/rt" "$OUT/rt"
# Every library built: the linker takes from each only what is used.
PATH=$NO_WASM_OPT_PATH "$SDK/bin/clang++" --target=wasm32-wasip1 --sysroot "$SDK/share/wasi-sysroot" -mcpu=lime1 -Os -flto \
  -std=c++17 -fno-exceptions -fno-rtti \
  -I"$LLVM_DIR/llvm/include" -I"$LLVM_DIR/clang/include" -I"$LLVM_DIR/lld/include" \
  -I"$B/wasm/include" -I"$B/wasm/tools/clang/include" -I"$B/gen-cc" \
  "$HERE/cc.cpp" "$B"/wasm/lib/lib*.a -lwasi-emulated-mman -ldl \
  -Wl,--max-memory=4294967296 -Wl,-z,stack-size=8388608,--stack-first -Wl,--strip-all \
  -o "$OUT/cc.wasm"
"$WASM_OPT" -Oz $WASM_FEATURES_LIME1 "$OUT/cc.wasm" -o "$OUT/cc.wasm"
