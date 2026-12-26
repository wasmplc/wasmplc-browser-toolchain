#!/bin/sh
# Structured Text: iecf's check, built from an iecf checkout, with its
# identity inside. On its own, for whoever needs this checker and not the
# rest (wasmplc-server's package ships it beside the iecf it is built from).
#
#   iecf/build.sh <dir>    writes <dir>/checker.wasm, identity.json and
#                          stamped.wasm, the checker with its identity
#
#   IECF_DIR          the iecf checkout (default ../iecf). Its commit is not
#                     compared with pins.json: ../build.sh does that.
#   CARGO_TARGET_DIR  where cargo builds (default iecf/target)
set -e
command -v cargo >/dev/null || PATH=$HOME/.cargo/bin:$PATH
mkdir -p "${1:?usage: iecf/build.sh <dir>}"
OUT=$(cd "$1" && pwd)
cd "$(dirname "$0")/.."
IECF_DIR=$(cd "${IECF_DIR:-../iecf}" && pwd)
ln -sfn "$IECF_DIR" .iecf # iecf/Cargo.toml
# In iecf/: the checker is a workspace of its own (iecf/Cargo.toml).
(cd iecf && cargo build --quiet --locked --target wasm32-unknown-unknown --profile wasm)
cp "${CARGO_TARGET_DIR:-iecf/target}/wasm32-unknown-unknown/wasm/iecf_checker.wasm" "$OUT/checker.wasm"
# Its version and commit, as `iecf --version` gives them (0.0.1+b82f0f1a1eb6):
# the checker computes them from the checkout as the binary does.
v=$(node -e "
  const x=new WebAssembly.Instance(new WebAssembly.Module(require('fs').readFileSync('$OUT/checker.wasm')),{}).exports;
  const n=x.iecf_version(); console.log(new TextDecoder().decode(new Uint8Array(x.memory.buffer,x.iecf_result(),n)))")
printf '{"compiler":"iecf","version":"%s","commit":"%s"}\n' "${v%%+*}" "${v#*+}" > "$OUT/identity.json"
node tools/identity.mjs "$OUT/checker.wasm" "$OUT/identity.json" "$OUT/stamped.wasm"
