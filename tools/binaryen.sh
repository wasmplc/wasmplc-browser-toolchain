#!/bin/sh
# Binaryen's library for the browser, binaryen.js: the npm package's index.js
# at pins.json's version, which must be the version of the wasm-opt the
# native build uses, or a program differs. One file with its WebAssembly
# inside, made by Binaryen's own release; taken as it is, not built here:
# Binaryen needs C++ exceptions, which wasi-sdk's libraries do not have.
# The download is refused unless it is the pinned bytes (npm's integrity,
# the SHA-512 of the package).
#
#   tools/binaryen.sh <out.js>   keeps the package in target/binaryen
set -e
HERE=$(cd "$(dirname "$0")/.." && pwd)
pin() { node -e "console.log(require('$HERE/pins.json').binaryen.$1)"; }
VERSION=$(pin version)
KEPT=$HERE/target/binaryen
TGZ=$KEPT/binaryen-$VERSION.tgz
mkdir -p "$KEPT"
[ -f "$TGZ" ] || { curl -sSfL "https://registry.npmjs.org/binaryen/-/binaryen-$VERSION.tgz" -o "$TGZ.part" && mv "$TGZ.part" "$TGZ"; }
IS=sha512-$(openssl dgst -sha512 -binary "$TGZ" | base64 -w0)
[ "$IS" = "$(pin integrity)" ] || { echo "binaryen: $TGZ is $IS, pins.json says $(pin integrity)"; exit 1; }
tar xzf "$TGZ" -O package/index.js > "$1"
