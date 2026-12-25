#!/bin/sh
# Builds the checkers and the build in the browser at the commits in
# pins.json into dist/:
#   dist/<name>-<hash>.wasm   each checker, its identity inside
#   dist/<name>-<hash>.wasm|.pack  the build in the browser (js/src/build.js):
#                             wasmplc-build, cc, iecf, mpy-cross (and
#                             mpy-cross-legacy, for a browser without exnref), binaryen
#                             (.js: Binaryen's own build, tools/binaryen.sh), and the
#                             files they read - sysroot (zig's headers and C
#                             runtime), sources (the C a build compiles
#                             beside a program), objects (the Python VM and
#                             libm, compiled: tools/prebuild.mjs)
#   dist/<name>-<hash>.wasm|.pack  rustc for the browser (rust/build.sh):
#                             rustc, and rust (the libraries a no_std
#                             program for wasm32-unknown-unknown links)
#   dist/<name>-<hash>.wasm   wamrc, a program to a controller's own machine
#                             code (wamrc/build.sh), with the build's files
#   dist/server-tools/        the same compilers and wasm-opt.wasm, laid out for
#                             an engineering server (tools/server-tools.mjs)
#   dist/manifest.json        {checkers: {name: {file, size, sha256, identity}},
#                              build: {files: {name: {file, size, sha256}}, identity},
#                              rust: {files: {...}, identity}}
#
#   IECF_DIR    the iecf checkout (default ../iecf)
#   MPY_DIR     the MicroPython checkout (default ../micropython)
#   LLVM_DIR    the llvm-project checkout (default ../llvm-project)
#   SERVER_DIR  the wasmplc-server checkout (default ../wasmplc-server)
#   CORE_DIR    the wasmplc-core checkout (default ../wasmplc-core)
#   RUST_DIR    the Rust checkout (default ../rust)
#   WAMR_DIR    the wasm-micro-runtime checkout (default ../wasm-micro-runtime)
#   BINARYEN_DIR  the binaryen checkout (default ../binaryen)
#   ZIG         the pinned zig (default: wasmplc-server's dist/zig-<version>-host)
# Each checkout must be at its pinned commit with nothing uncommitted; the
# llvm-project checkout may carry clang/wasi.patch, which clang/build.sh applies.
# UNPINNED=1 builds from the checkouts as they are (for development: a
# dist/ to publish is built at the pins).
set -e
command -v cargo >/dev/null || PATH=$HOME/.cargo/bin:$PATH
HERE=$(cd "$(dirname "$0")" && pwd)
cd "$HERE"
pin() { node -e "console.log(require('./pins.json')$1)"; }
IECF_DIR=$(cd "${IECF_DIR:-../iecf}" && pwd)
MPY_DIR=$(cd "${MPY_DIR:-../micropython}" && pwd)
LLVM_DIR=$(cd "${LLVM_DIR:-../llvm-project}" && pwd)
SERVER_DIR=$(cd "${SERVER_DIR:-../wasmplc-server}" && pwd)
CORE_DIR=$(cd "${CORE_DIR:-../wasmplc-core}" && pwd)
RUST_DIR=$(cd "${RUST_DIR:-../rust}" && pwd)
ZIG=${ZIG:-$(cd .. && pwd)/wasmplc-server/dist/zig-$(pin .zig.version)-host/ziglang/zig}
export MPY_DIR LLVM_DIR ZIG WAMR_DIR BINARYEN_DIR UNPINNED

at_pin() { # name dir revision [patch]
  [ "$UNPINNED" = 1 ] && { echo "$1: $2 as it is (UNPINNED=1)"; return; }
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
at_pin wasmplc-server "$SERVER_DIR" "$(pin '["wasmplc-server"].revision')"
at_pin wasmplc-core "$CORE_DIR" "$(pin '["wasmplc-core"].revision')"
at_pin rust "$RUST_DIR" "$(pin .rust.revision)"
[ "$("$ZIG" version)" = "$(pin .zig.version)" ] || { echo "zig: $ZIG is $("$ZIG" version), pins.json says $(pin .zig.version)"; exit 1; }

B=$HERE/target/checkers
rm -rf "$B" dist && mkdir -p "$B/iecf" dist

IECF_DIR="$IECF_DIR" iecf/build.sh "$B/iecf"
micropython/build.sh "$B/micropython"
aro/build.sh "$B/c"
clang/build.sh "$B/cpp"
# Nothing built asks a browser for more than it was compiled for (test/features.sh).
test/features.sh "$B"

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

# The build in the browser: wasmplc-build and iecf for WASI, from their
# checkouts; mpy-cross and cc from the checkers' builds; the packs; then the
# builds run here once (tools/prebuild.mjs), which also tests them.
T=$B/build
mkdir -p "$T"
(cd "$SERVER_DIR/toolchain" && cargo build --quiet --locked --release --target wasm32-wasip1 --bin wasmplc-build)
cp "$SERVER_DIR/target/wasm32-wasip1/release/wasmplc-build.wasm" "$T/"
(cd "$IECF_DIR" && cargo build --quiet --locked --release --target wasm32-wasip1 -p iecf-cli)
cp "$IECF_DIR/target/wasm32-wasip1/release/iecf.wasm" "$T/"
cp "$B/micropython/mpy-cross.wasm" "$B/micropython/mpy-cross-legacy.wasm" "$B/cpp/cc.wasm" "$T/"
node tools/pack.mjs "$T/sysroot.pack" --sysroot "$(dirname "$ZIG")/lib" "$B/cpp/rt" clang/build/gen/headers.inc
node tools/pack.mjs "$T/sources.pack" --sources "$SERVER_DIR" "$CORE_DIR"
tools/binaryen.sh "$T/binaryen.js"
# Wasm 3.0 exceptions (exnref) in Node 22 are behind a flag; Node 24 has them.
node --experimental-wasm-exnref tools/prebuild.mjs "$T"
wamrc/build.sh "$B/wamrc"
cp "$B/wamrc/wamrc.wasm" "$T/"
tools/wasm-opt.sh "$T/wasm-opt.wasm"
node tools/server-tools.mjs "$T" dist/server-tools
# In dist/ by content: iecf's as iecf-cli, beside iecf's checker.
: > "$B/build-files"
for f in wasmplc-build.wasm cc.wasm iecf.wasm mpy-cross.wasm mpy-cross-legacy.wasm wamrc.wasm binaryen.js sysroot.pack sources.pack objects.pack; do
  sha=$(sha256sum "$T/$f" | cut -d' ' -f1)
  stem=${f%.*}
  [ "$stem" = iecf ] && stem=iecf-cli
  file=$stem-$(echo "$sha" | cut -c1-12).${f##*.}
  cp "$T/$f" "dist/$file"
  echo "${f%.*} $file $sha" >> "$B/build-files"
done
# rustc and the Rust libraries (rust/build.sh), then rustc compiling a
# program with exactly the libraries shipped, linked by cc.wasm and run.
RUST_DIR="$RUST_DIR" rust/build.sh "$B/rust"
RUST_PACK="$B/rust/rust.pack" CC_WASM="$B/cpp/cc.wasm" node test/rustc.mjs "$B/rust/rustc.wasm" "$RUST_DIR"
: > "$B/rust-files"
for f in rustc.wasm rust.pack; do
  sha=$(sha256sum "$B/rust/$f" | cut -d' ' -f1)
  file=${f%.*}-$(echo "$sha" | cut -c1-12).${f##*.}
  cp "$B/rust/$f" "dist/$file"
  echo "${f%.*} $file $sha" >> "$B/rust-files"
done
node --input-type=module -e "
  import { readFileSync, statSync, writeFileSync } from 'node:fs';
  const m = JSON.parse(readFileSync('$B/manifest.json', 'utf8'));
  const list = (f) => {
    const files = {};
    for (const line of readFileSync(f, 'utf8').trim().split('\n')) {
      const [name, file, sha256] = line.split(' ');
      files[name] = { file, size: statSync('dist/' + file).size, sha256 };
    }
    return files;
  };
  const files = list('$B/build-files');
  const rust = list('$B/rust-files');
  const pins = JSON.parse(readFileSync('pins.json', 'utf8'));
  m.build = { files, identity: { cc: { compiler: 'zig', version: pins.zig.version }, compiler: m.checkers.iecf.identity,
    micropython: pins.micropython.revision,
    wamrc: JSON.parse(readFileSync('$B/wamrc/identity.json', 'utf8')), 'wasmplc-server': '$(git -C "$SERVER_DIR" rev-parse HEAD)' } };
  m.rust = { files: rust, identity: { compiler: 'rustc', version: pins.rust.version, commit: pins.rust.revision.slice(0, 12) } };
  writeFileSync('dist/manifest.json', JSON.stringify(m, null, 2) + '\n');
  for (const [n, c] of [...Object.entries(m.checkers), ...Object.entries(files), ...Object.entries(rust)])
    console.log(n.padEnd(14), String(c.size).padStart(9), 'bytes ', c.file, c.identity ? JSON.stringify(c.identity) : '');
"
