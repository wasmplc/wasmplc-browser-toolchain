#!/bin/sh
# llvm-config for the LLVM built for WebAssembly (clang/build/wasm), which
# has none of its own: this machine's llvm-config, from the same LLVM and
# configuration (clang/build/host), copied into a layout whose lib/ is the
# WebAssembly build's - so it names and checks those libraries - with the
# answers that differ for WASI rewritten. rustc_llvm's build script reads it
# (LLVM_CONFIG), to build rustc against the LLVM that cc.wasm is.
#
#   LLVM_DIR   the llvm-project checkout
#   LLVM_WASM  the build folder under clang/build (default wasm;
#              wasm-threads for wasm32-wasip1-threads: llvm-config-threads.sh)
HERE=$(cd "$(dirname "$0")" && pwd)
B=$HERE/../clang/build
: "${LLVM_DIR:=$HERE/../../llvm-project}"
W=${LLVM_WASM:-wasm}
P=$B/llvm-config-$W
if [ ! -x "$P/bin/llvm-config" ]; then
  mkdir -p "$P/bin"
  cp "$B/host/bin/llvm-config" "$P/bin/"
  ln -sfn "../$W/lib" "$P/lib"
  ln -sfn "../$W/include" "$P/include"
fi
case " $* " in
  *" --host-target "*) [ "$W" = wasm-threads ] && echo wasm32-unknown-wasip1-threads || echo wasm32-unknown-wasip1 ;;
  *" --cxxflags "*)
    "$P/bin/llvm-config" "$@" | sed "s#-I[^ ]*llvm-config-$W/include#-I$LLVM_DIR/llvm/include -I$B/$W/include#; s# -D_GNU_SOURCE##; s# -D_GLIBCXX_USE_CXX11_ABI=1##" ;;
  *" --system-libs "*)
    # what cc.wasm links besides LLVM, for WASI's
    "$P/bin/llvm-config" "$@" | sed 's#-lrt -ldl -lm#-lwasi-emulated-mman -ldl#' ;;
  *) exec "$P/bin/llvm-config" "$@" ;;
esac
