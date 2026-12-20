#!/bin/sh
# rustc for wasm32-wasip1-threads, with LLVM's WebAssembly code generator:
# rust/driver built by the stage-1 rustc of the Rust checkout (./x with
# rust/bootstrap.toml: it has the wasm32-wasip1-threads standard library,
# and its LLVM builds the compiler's macros), against the LLVM built for
# wasm32-wasip1-threads (clang/build/wasm-threads). The version is the
# stage-1 rustc's, so the Rust libraries it built for WebAssembly load in
# this rustc as in it.
#
#   rust/build.sh <out>   writes <out>/rustc.wasm
#
#   RUST_DIR  the Rust checkout (default ../rust beside this repository),
#             its stage 1 built: rust/bootstrap.toml made from its template
#               sed "s|@REPO@|$PWD|g" rust/bootstrap.toml.in > rust/bootstrap.toml
#             (in this repository), then, in the checkout,
#               ./x build --config <this repo>/rust/bootstrap.toml --stage 1 \
#                 library --target wasm32-unknown-unknown,wasm32-wasip1-threads
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
OUT=$(mkdir -p "$1" && cd "$1" && pwd)
RUST_DIR=$(cd "${RUST_DIR:-$HERE/../../rust}" && pwd)
STAGE1=$RUST_DIR/build/x86_64-unknown-linux-gnu/stage1
SDK=$(ls -d "$HERE"/../clang/build/sdk/wasi-sdk-*)
SYSROOT=$SDK/share/wasi-sysroot
T=wasm32-wasip1-threads

# What Rust's bootstrap gives the compiler's crates: its version, as the
# stage-1 rustc reports it.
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
# Linked by wasi-sdk's clang: the LLVM libraries are its LTO bitcode.
export CARGO_TARGET_WASM32_WASIP1_THREADS_LINKER="$SDK/bin/clang"
export CARGO_TARGET_WASM32_WASIP1_THREADS_RUSTFLAGS="-Zunstable-options -Clinker-flavor=wasm-lld-cc -Clink-self-contained=no \
  -Clink-arg=--target=$T -Clink-arg=--sysroot=$SYSROOT -Clink-arg=-pthread -Clink-arg=-mcpu=lime1 \
  -Clink-arg=-lc++ -Clink-arg=-lc++abi -Clink-arg=-lwasi-emulated-mman -Clink-arg=-ldl \
  -Clink-arg=-Wl,--max-memory=4294967296 -Clink-arg=-Wl,-z,stack-size=8388608 \
  -Clink-arg=-Wl,--wrap=stat,--wrap=lstat,--wrap=fstat,--wrap=fstatat"
# (driver/stat.rs takes the place of the stat family, for file modes)

cd "$HERE/driver"
cargo build --release --target $T
cp "target/$T/release/rustc.wasm" "$OUT/rustc.wasm"
ls -l "$OUT/rustc.wasm"
