// The zig every compiler here is built with, and every program compiled
// with: the version the module kit pins (modkit/src/wasm_cc.rs,
// ZIG_VERSION), which wasmplc-build refuses any other than. Read from
// there, so it is written once: pins.json named it again until 2026-12-26,
// when the module kit came to this repository.
//
//   node tools/zig-version.mjs        prints it
import { readFileSync } from "node:fs";

export function zigVersion() {
  const source = readFileSync(new URL("../modkit/src/wasm_cc.rs", import.meta.url), "utf8");
  const said = /^pub const ZIG_VERSION: &str = "(.*)";$/m.exec(source);
  if (!said) throw new Error("modkit/src/wasm_cc.rs names no ZIG_VERSION");
  return said[1];
}

if (import.meta.url === `file://${process.argv[1]}`) console.log(zigVersion());
