#!/bin/sh
# rustc for wasm32-wasip1-threads, with LLVM's WebAssembly code generator,
# and the Rust libraries a program for wasm32-unknown-unknown links:
#
# 1. LLVM for wasm32-wasip1-threads (clang/build/wasm-threads): the
#    libraries rustc_llvm links, with threads, from the llvm-project checkout;
# 2. LLVM for this machine with x86-64 and WebAssembly (clang/build/host-x86),
#    from the same checkout: the stage-1 rustc's, which runs build scripts
#    and macros here and builds the libraries for WebAssembly;
# 3. the Rust checkout, unchanged: ./x with rust/bootstrap.toml (made from
#    bootstrap.toml.in) builds the stage-1 rustc and its libraries for
#    wasm32-unknown-unknown (a program's) and wasm32-wasip1-threads (rustc's);
# 4. rust/driver, the compiler's binary, built by that stage-1 rustc against
#    the LLVM of 1. The version is the stage-1 rustc's, so the libraries it
#    built load in this rustc as in it.
#
#   rust/build.sh <out>   writes <out>/rustc.wasm and <out>/rust.pack (core
#                         and compiler_builtins for wasm32-unknown-unknown,
#                         at lib/rustlib/, where rustc's sysroot "/" has them)
#
#   RUST_DIR  the Rust checkout (default ../rust beside this repository)
#   LLVM_DIR  the llvm-project checkout (default ../llvm-project)
# Needs clang/build.sh run first (wasi-sdk and the table generators). The
# first run builds LLVM twice and the stage-1 rustc, for hours; later runs
# rebuild only what changed.
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
OUT=$(mkdir -p "$1" && cd "$1" && pwd)
RUST_DIR=$(cd "${RUST_DIR:-$HERE/../../rust}" && pwd)
LLVM_DIR=$(cd "${LLVM_DIR:-$HERE/../../llvm-project}" && pwd)
export LLVM_DIR
B=$(cd "$HERE/../clang/build" && pwd)
STAGE1=$RUST_DIR/build/x86_64-unknown-linux-gnu/stage1
SDK=$(ls -d "$B"/sdk/wasi-sdk-*)
SYSROOT=$SDK/share/wasi-sysroot
T=wasm32-wasip1-threads
[ -x "$B/host/bin/llvm-tblgen" ] || { echo "clang/build/host: run clang/build.sh first"; exit 1; }
LEAN="-DLLVM_INCLUDE_TESTS=OFF -DLLVM_INCLUDE_BENCHMARKS=OFF -DLLVM_INCLUDE_EXAMPLES=OFF -DLLVM_INCLUDE_DOCS=OFF
  -DLLVM_ENABLE_ZSTD=OFF -DLLVM_ENABLE_ZLIB=OFF -DLLVM_ENABLE_LIBXML2=OFF -DLLVM_APPEND_VC_REV=OFF
  -DLLVM_ENABLE_ASSERTIONS=OFF"

# 1. LLVM for wasm32-wasip1-threads, as clang/build.sh builds clang/build/wasm
#    but with threads, on which rustc runs its code generation.
{
  echo "set(CMAKE_SYSTEM_NAME WASI)"
  echo "set(CMAKE_SYSTEM_VERSION 1)"
  echo "set(CMAKE_SYSTEM_PROCESSOR wasm32)"
  echo "set(CMAKE_C_COMPILER $SDK/bin/clang)"
  echo "set(CMAKE_C_COMPILER_TARGET $T)"
  echo "set(CMAKE_CXX_COMPILER $SDK/bin/clang++)"
  echo "set(CMAKE_CXX_COMPILER_TARGET $T)"
  echo "set(CMAKE_LINKER $SDK/bin/wasm-ld)"
  echo "set(CMAKE_AR $SDK/bin/ar)"
  echo "set(CMAKE_RANLIB $SDK/bin/ranlib)"
  echo "set(CMAKE_FIND_ROOT_PATH_MODE_PROGRAM NEVER)"
  echo "set(CMAKE_FIND_ROOT_PATH_MODE_LIBRARY ONLY)"
  echo "set(CMAKE_FIND_ROOT_PATH_MODE_INCLUDE ONLY)"
  echo "set(CMAKE_FIND_ROOT_PATH_MODE_PACKAGE ONLY)"
  echo "set(CMAKE_C_FLAGS \"--sysroot $SYSROOT -mcpu=lime1 -matomics -mbulk-memory -pthread -D_WASI_EMULATED_MMAN\")"
  echo "set(CMAKE_CXX_FLAGS \"\${CMAKE_C_FLAGS}\")"
} > "$B/wasi-threads.cmake"
if [ ! -f "$B/wasm-threads/build.ninja" ]; then
  cmake -S "$LLVM_DIR/llvm" -B "$B/wasm-threads" -G Ninja -Wno-dev -DCMAKE_BUILD_TYPE=MinSizeRel \
    "-DLLVM_ENABLE_PROJECTS=clang;lld" -DLLVM_TARGETS_TO_BUILD=WebAssembly $LEAN \
    -DCMAKE_TOOLCHAIN_FILE="$B/wasi-threads.cmake" -DLLVM_NATIVE_TOOL_DIR="$B/host/bin" \
    -DLLVM_TABLEGEN="$B/host/bin/llvm-tblgen" -DCLANG_TABLEGEN="$B/host/bin/clang-tblgen" \
    -DLLVM_DEFAULT_TARGET_TRIPLE=wasm32-wasip1 -DLLVM_ENABLE_THREADS=ON \
    -DLLVM_BUILD_SHARED_LIBS=OFF -DLLVM_ENABLE_PIC=OFF -DLLVM_BUILD_STATIC=ON \
    -DLLVM_INCLUDE_UTILS=OFF -DLLVM_BUILD_UTILS=OFF -DLLVM_INCLUDE_RUNTIMES=OFF -DLLVM_BUILD_TOOLS=OFF \
    -DLLVM_ENABLE_PLUGINS=OFF -DLLVM_ENABLE_LIBEDIT=OFF -DLLVM_ENABLE_TERMINFO=OFF -DLLVM_ENABLE_LIBPFM=OFF \
    -DLLVM_ENABLE_BACKTRACES=OFF -DLLVM_ENABLE_CRASH_OVERRIDES=OFF -DLLVM_ENABLE_UNWIND_TABLES=OFF >/dev/null
fi
# Only the libraries rustc_llvm links (its build.rs: REQUIRED_COMPONENTS and
# webassembly): not all of LLVM builds for WASI.
ninja -C "$B/wasm-threads" $("$HERE/llvm-config-threads.sh" --libnames webassembly ipo bitreader bitwriter \
  linker asmparser lto coverage instrumentation | sed 's/lib\([^ ]*\)\.a/\1/g')

# 2. LLVM for this machine, with x86-64 and WebAssembly.
if [ ! -f "$B/host-x86/build.ninja" ]; then
  cmake -S "$LLVM_DIR/llvm" -B "$B/host-x86" -G Ninja -Wno-dev -DCMAKE_BUILD_TYPE=Release \
    "-DLLVM_TARGETS_TO_BUILD=X86;WebAssembly" $LEAN >/dev/null
fi
ninja -C "$B/host-x86" llvm-libraries llvm-config

# 3. The stage-1 rustc and the libraries, from the checkout as it is.
sed "s|@REPO@|$(cd "$HERE/.." && pwd)|g" "$HERE/bootstrap.toml.in" > "$HERE/bootstrap.toml"
(cd "$RUST_DIR" && ./x build --config "$HERE/bootstrap.toml" --stage 1 library \
  --target wasm32-unknown-unknown,wasm32-wasip1-threads)

# 4. The driver. What Rust's bootstrap gives the compiler's crates: its
#    version, as the stage-1 rustc reports it.
v=$("$STAGE1/bin/rustc" -vV)
field() { echo "$v" | sed -n "s/^$1: //p"; }
export CFG_RELEASE="$(field release)"
export CFG_RELEASE_CHANNEL=stable
export CFG_VER_HASH="$(field commit-hash)"
export CFG_VER_DATE="$(field commit-date)"
export CFG_VERSION="$(echo "$v" | head -1 | sed 's/^rustc //')"
export CFG_COMPILER_HOST_TRIPLE=$T
export CFG_LIBDIR_RELATIVE=lib
export CFG_DEFAULT_CODEGEN_BACKEND=llvm
export RUSTC_INSTALL_BINDIR=bin
export RUSTC_BOOTSTRAP=1

export RUSTC="$STAGE1/bin/rustc"
export LLVM_CONFIG="$HERE/llvm-config-threads.sh"
# as bootstrap tells rustc_llvm's build script: the library path it saw,
# a clang, and libc++ (wasi-sdk's C++ library) to link
export REAL_LIBRARY_PATH_VAR=LD_LIBRARY_PATH
export LLVM_COMPILER_IS_GNU_LIKE=1
export LLVM_USE_LIBCXX=1
# rustc_llvm's C++, as the LLVM libraries were compiled
export CXX_wasm32_wasip1_threads="$SDK/bin/clang++"
export CC_wasm32_wasip1_threads="$SDK/bin/clang"
export AR_wasm32_wasip1_threads="$SDK/bin/ar"
export CXXFLAGS_wasm32_wasip1_threads="--sysroot=$SYSROOT -mcpu=lime1 -matomics -mbulk-memory -pthread -D_WASI_EMULATED_MMAN -fno-exceptions"
export CFLAGS_wasm32_wasip1_threads="--sysroot=$SYSROOT -mcpu=lime1 -matomics -mbulk-memory -pthread -D_WASI_EMULATED_MMAN"
# Linked by wasi-sdk's clang, with its libc++.
export CARGO_TARGET_WASM32_WASIP1_THREADS_LINKER="$SDK/bin/clang"
export CARGO_TARGET_WASM32_WASIP1_THREADS_RUSTFLAGS="-Zunstable-options -Clinker-flavor=wasm-lld-cc -Clink-self-contained=no \
  -Clink-arg=--target=$T -Clink-arg=--sysroot=$SYSROOT -Clink-arg=-pthread -Clink-arg=-mcpu=lime1 \
  -Clink-arg=-lc++ -Clink-arg=-lc++abi -Clink-arg=-lwasi-emulated-mman -Clink-arg=-ldl \
  -Clink-arg=-Wl,--max-memory=4294967296 -Clink-arg=-Wl,-z,stack-size=8388608 \
  -Clink-arg=-Wl,--wrap=stat,--wrap=lstat,--wrap=fstat,--wrap=fstatat"
# (driver/stat.rs takes the place of the stat family, for file modes)

(cd "$HERE/driver" && cargo build --release --target $T)
# without the names: 127 MB with them, 89 MB without
"$SDK/bin/llvm-strip" -o "$OUT/rustc.wasm" "$HERE/driver/target/$T/release/rustc.wasm"

# The libraries a no_std program links, where rustc's sysroot has them.
L=$STAGE1/lib/rustlib/wasm32-unknown-unknown/lib
P=$OUT/rust-libs/lib/rustlib/wasm32-unknown-unknown/lib
rm -rf "$OUT/rust-libs" && mkdir -p "$P"
for c in core compiler_builtins; do cp "$L"/lib$c-*.rlib "$L"/lib$c-*.rmeta "$P/"; done
node "$HERE/../tools/pack.mjs" "$OUT/rust.pack" lib="$OUT/rust-libs/lib"
rm -rf "$OUT/rust-libs"
ls -l "$OUT/rustc.wasm" "$OUT/rust.pack"
