#!/bin/sh
# wasm-opt at pins.json's Binaryen version, run by node: the npm package's
# own command (one file, its WebAssembly inside), from the tarball
# tools/binaryen.sh fetches and checks. It was whatever wasm-opt the
# building machine had on its PATH, and skipped where it had none, so two
# machines made two different files from one commit.
#
#   tools/wasm-opt-pinned.sh <wasm-opt arguments>
#
# NEVER --all-features. With every feature allowed Binaryen may rewrite a
# module into features the compiler never asked for: on --all-features it
# turned mpy-cross's and cc's indirect calls into typed function references
# (ref.func, call_ref), which Safari before 18.0 refuses to parse -
# "WebAssembly.Module doesn't parse at byte 138: can't get 3th argument
# Type" on an iPhone, 2026-12-24, and no build at all on it. Name the
# features the module was compiled for instead; tools/wasm-features.sh has
# them for the CPUs used here.
set -e
HERE=$(cd "$(dirname "$0")/.." && pwd)
pin() { node -e "console.log(require('$HERE/pins.json').binaryen.$1)"; }
VERSION=$(pin version)
KEPT=$HERE/target/binaryen
TGZ=$KEPT/binaryen-$VERSION.tgz
BIN=$KEPT/wasm-opt-$VERSION.js
for a in "$@"; do
  [ "$a" = "--all-features" ] || [ "$a" = "-all" ] && { echo "wasm-opt-pinned: name the features, not --all-features (see this file)"; exit 1; }
done
if [ ! -f "$BIN" ]; then
  mkdir -p "$KEPT"
  [ -f "$TGZ" ] || { curl -sSfL "https://registry.npmjs.org/binaryen/-/binaryen-$VERSION.tgz" -o "$TGZ.part" && mv "$TGZ.part" "$TGZ"; }
  IS=sha512-$(openssl dgst -sha512 -binary "$TGZ" | base64 -w0)
  [ "$IS" = "$(pin integrity)" ] || { echo "binaryen: $TGZ is $IS, pins.json says $(pin integrity)"; exit 1; }
  tar xzf "$TGZ" -O package/bin/wasm-opt > "$BIN.part" && mv "$BIN.part" "$BIN"
fi
exec node --stack-size=8192 "$BIN" "$@"
