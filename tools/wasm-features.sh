# The features of each CPU this repository compiles for, as wasm-opt's
# flags: what LLVM 22 enables for `-mcpu=<cpu>` (llvm/lib/Target/
# WebAssembly/WebAssembly.td, its ProcessorModel lines), so wasm-opt
# optimizes within what the compiler emitted and adds nothing a browser
# may not have (tools/wasm-opt-pinned.sh says what --all-features did).
# Sourced by the build scripts.

# -mcpu=generic: zig cc's default for wasm32-wasi.
WASM_FEATURES_GENERIC="--enable-bulk-memory --enable-bulk-memory-opt --enable-call-indirect-overlong
  --enable-multivalue --enable-mutable-globals --enable-nontrapping-float-to-int --enable-reference-types
  --enable-sign-ext"

# -mcpu=lime1: clang/build.sh's.
WASM_FEATURES_LIME1="--enable-bulk-memory-opt --enable-call-indirect-overlong --enable-extended-const
  --enable-multivalue --enable-mutable-globals --enable-nontrapping-float-to-int --enable-sign-ext"
