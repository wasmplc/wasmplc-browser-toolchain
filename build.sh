#!/bin/sh
# Builds every checker at the commits in pins.json into dist/:
#   dist/<name>-<hash>.wasm   each checker, its identity inside
#   dist/manifest.json        {checkers: {name: {file, size, sha256, identity}}}
#
#   IECF_DIR  the iecf checkout (default ../iecf)
#   MPY_DIR   the MicroPython checkout (default ../micropython)
#   LLVM_DIR  the llvm-project checkout (default ../llvm-project)
#   ZIG       the pinned zig (default: wasmplc-server's dist/zig-<version>-host)
# Each checkout must be at its pinned commit with nothing uncommitted; the
# llvm-project checkout may carry clang/wasi.patch, which clang/build.sh applies.
set -e
command -v cargo >/dev/null || PATH=$HOME/.cargo/bin:$PATH
HERE=$(cd "$(dirname "$0")" && pwd)
cd "$HERE"
pin() { node -e "console.log(require('./pins.json')$1)"; }
IECF_DIR=$(cd "${IECF_DIR:-../iecf}" && pwd)
MPY_DIR=$(cd "${MPY_DIR:-../micropython}" && pwd)
LLVM_DIR=$(cd "${LLVM_DIR:-../llvm-project}" && pwd)
ZIG=${ZIG:-$(cd .. && pwd)/wasmplc-server/dist/zig-$(pin .zig.version)-host/ziglang/zig}
export MPY_DIR LLVM_DIR ZIG

at_pin() { # name dir revision [patch]
  head=$(git -C "$2" rev-parse HEAD)
  [ "$head" = "$3" ] || { echo "$1: $2 is at $head, pins.json says $3"; exit 1; }
  changed=$(git -C "$2" status --porcelain --untracked-files=no | cut -c4-)
  if [ -n "$4" ] && git -C "$2" apply -R --check "$4" 2>/dev/null; then # the patch is applied: only it
    changed=$(echo "$changed" | grep -vxF "$(git -C "$2" apply --numstat "$4" | cut -f3)" || true)
  fi
  [ -z "$changed" ] || { echo "$1: $2 has uncommitted changes"; exit 1; }
}
at_pin iecf "$IECF_DIR" "$(pin .iecf.revision)"
at_pin micropython "$MPY_DIR" "$(pin .micropython.revision)"
at_pin llvm "$LLVM_DIR" "$(pin .llvm.revision)" "$HERE/clang/wasi.patch"
[ "$("$ZIG" version)" = "$(pin .zig.version)" ] || { echo "zig: $ZIG is $("$ZIG" version), pins.json says $(pin .zig.version)"; exit 1; }

B=$HERE/target/checkers
rm -rf "$B" dist && mkdir -p "$B/iecf" dist

# Structured Text: iecf's check, from the checkout (iecf/Cargo.toml).
ln -sfn "$IECF_DIR" .iecf
cargo build --quiet --locked -p iecf-checker --target wasm32-unknown-unknown --profile wasm
cp target/wasm32-unknown-unknown/wasm/iecf_checker.wasm "$B/iecf/checker.wasm"
# Its version and commit, as `iecf --version` gives them (0.0.1+b82f0f1a1eb6):
# the checker computes them from the checkout as the binary does.
v=$(node -e "
  const x=new WebAssembly.Instance(new WebAssembly.Module(require('fs').readFileSync('$B/iecf/checker.wasm')),{}).exports;
  const n=x.iecf_version(); console.log(new TextDecoder().decode(new Uint8Array(x.memory.buffer,x.iecf_result(),n)))")
printf '{"compiler":"iecf","version":"%s","commit":"%s"}\n' "${v%%+*}" "${v#*+}" > "$B/iecf/identity.json"

micropython/build.sh "$B/micropython"
aro/build.sh "$B/c"
clang/build.sh "$B/cpp"

echo '{"checkers":{' > "$B/manifest.json"
sep=""
for name in iecf micropython c cpp; do
  node tools/identity.mjs "$B/$name/checker.wasm" "$B/$name/identity.json" "$B/$name/stamped.wasm"
  sha=$(sha256sum "$B/$name/stamped.wasm" | cut -d' ' -f1)
  file=$name-$(echo "$sha" | cut -c1-12).wasm
  cp "$B/$name/stamped.wasm" "dist/$file"
  printf '%s"%s":{"file":"%s","size":%s,"sha256":"%s","identity":%s}\n' "$sep" "$name" "$file" \
    "$(wc -c < "dist/$file")" "$sha" "$(cat "$B/$name/identity.json")" >> "$B/manifest.json"
  sep=","
done
echo '}}' >> "$B/manifest.json"
node -e "const m=require('$B/manifest.json'); require('fs').writeFileSync('dist/manifest.json', JSON.stringify(m, null, 2)+'\n');
  for (const [n,c] of Object.entries(m.checkers)) console.log(n.padEnd(12), String(c.size).padStart(9), 'bytes ', c.file, JSON.stringify(c.identity))"
