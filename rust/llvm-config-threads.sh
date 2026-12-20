#!/bin/sh
# llvm-config.sh for the LLVM built for wasm32-wasip1-threads (clang/build/wasm-threads).
LLVM_WASM=wasm-threads exec "$(dirname "$0")/llvm-config.sh" "$@"
