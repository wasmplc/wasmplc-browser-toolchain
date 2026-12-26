#!/bin/bash
# wamrc_cross_aarch64.sh - cross-builds wamrc for aarch64 Linux (the bench Pi, Debian 13) on an
# x86-64 PC, inside debian:trixie so glibc/libstdc++ match the Pi.
# LLVM is WasmPLC's fork (wasmplc/llvmorg-22.1.8: LLVM 22.1.8 with Espressif's
# Xtensa backend) with the same flags as
# WAMR's build-scripts/build_llvm.py --platform xtensa; wamrc is from the
# pinned WAMR fork (wasmplc-core/deps.txt).
#
#   /src/llvm  - wasmplc/llvm-project checkout
#   /src/wamr  - wasmplc-core/wasm-micro-runtime (read-only)
#   /work      - build trees and the result
#   WAMR_TAG   - the fork's tag that /src/wamr is at, as
#                `wasmplc-core/fetch-deps.sh --version wamr` prints it:
#                the result is named after it, wamrc-<tag less "WAMR-">-aarch64.
#                Passed in because the container sees neither deps.txt
#                nor git.
#
# How to run it, and why it is built this way: WAMRC.md.
set -euo pipefail
# Asked for before the hour of LLVM, not after it.
: "${WAMR_TAG:?set WAMR_TAG to the output of wasmplc-core/fetch-deps.sh --version wamr}"
OUT="/work/wamrc-${WAMR_TAG#WAMR-}-aarch64"
export DEBIAN_FRONTEND=noninteractive
dpkg --add-architecture arm64
apt-get update -qq
apt-get install -y -qq --no-install-recommends \
    build-essential crossbuild-essential-arm64 cmake ninja-build python3 \
    zlib1g-dev:arm64 file >/dev/null

CROSS=(
    -DCMAKE_SYSTEM_NAME=Linux
    -DCMAKE_SYSTEM_PROCESSOR=aarch64
    -DCMAKE_C_COMPILER=aarch64-linux-gnu-gcc
    -DCMAKE_CXX_COMPILER=aarch64-linux-gnu-g++
    -DCMAKE_FIND_ROOT_PATH=/usr/aarch64-linux-gnu
    -DCMAKE_FIND_ROOT_PATH_MODE_PROGRAM=NEVER
    -DCMAKE_FIND_ROOT_PATH_MODE_LIBRARY=ONLY
    -DCMAKE_FIND_ROOT_PATH_MODE_INCLUDE=ONLY
    -DCMAKE_FIND_ROOT_PATH_MODE_PACKAGE=ONLY
    -DCMAKE_LIBRARY_PATH=/usr/lib/aarch64-linux-gnu
)

echo ">> LLVM (WasmPLC fork) for aarch64"
mkdir -p /work/llvm-build && cd /work/llvm-build
# Configure once; ninja always runs - it is incremental, and a build cut
# short (killed for memory, 2026-12-04) has some libraries and not others.
if [ ! -f build.ninja ]; then
    cmake -G Ninja /src/llvm/llvm "${CROSS[@]}" \
        -DLLVM_HOST_TRIPLE=aarch64-unknown-linux-gnu \
        -DCMAKE_BUILD_TYPE=Release \
        -DLLVM_APPEND_VC_REV=ON \
        -DLLVM_BUILD_EXAMPLES=OFF \
        -DLLVM_BUILD_LLVM_DYLIB=OFF \
        -DLLVM_ENABLE_BINDINGS=OFF \
        -DLLVM_ENABLE_IDE=OFF \
        -DLLVM_ENABLE_LIBEDIT=OFF \
        -DLLVM_ENABLE_TERMINFO=OFF \
        -DLLVM_ENABLE_ZLIB=ON \
        -DLLVM_ENABLE_ZSTD=OFF \
        -DLLVM_ENABLE_LIBXML2=OFF \
        -DLLVM_INCLUDE_BENCHMARKS=OFF \
        -DLLVM_INCLUDE_DOCS=OFF \
        -DLLVM_INCLUDE_EXAMPLES=OFF \
        -DLLVM_INCLUDE_UTILS=OFF \
        -DLLVM_INCLUDE_TESTS=OFF \
        -DLLVM_INCLUDE_TOOLS=OFF \
        -DLLVM_OPTIMIZED_TABLEGEN=ON \
        -DLLVM_TARGETS_TO_BUILD="AArch64;ARM;Mips;RISCV;X86" \
        -DLLVM_EXPERIMENTAL_TARGETS_TO_BUILD="Xtensa" \
        -DLLVM_PARALLEL_LINK_JOBS=2
fi
# 6 jobs: LLVM's largest files take over 1 GB each to compile, and 16 at
# once in Docker's default 8 GB were killed (2026-12-04).
ninja -j"${JOBS:-6}"
# Every backend, Xtensa above all - the reason for this fork.
for t in Xtensa AArch64 ARM RISCV X86 Mips; do
    [ -f "lib/libLLVM${t}CodeGen.a" ] || { echo "!! no ${t} backend in the LLVM build" >&2; exit 1; }
done

echo ">> wamrc for aarch64"
# From a copy: WAMR's CMake writes core/version.h into its source tree,
# and /src/wamr is mounted read-only.
rm -rf /work/wamr-src /work/wamrc-build
cp -a /src/wamr /work/wamr-src && rm -rf /work/wamr-src/.git
mkdir -p /work/wamrc-build && cd /work/wamrc-build
cmake -G Ninja /work/wamr-src/wamr-compiler "${CROSS[@]}" \
    -DCMAKE_BUILD_TYPE=Release \
    -DWAMR_BUILD_WITH_CUSTOM_LLVM=1 \
    -DWAMR_BUILD_TARGET=AARCH64 \
    -DLLVM_DIR=/work/llvm-build/lib/cmake/llvm \
    -DCMAKE_PREFIX_PATH=/work/llvm-build
ninja -j"${JOBS:-6}" wamrc
cp wamrc "$OUT"
file "$OUT"
# Only the result is handed back: the source copy is scratch.
rm -rf /work/wamr-src
chown "${HOST_UID}:${HOST_GID}" "$OUT" || true
echo ">> done: $OUT"
