// The compilers as an engineering server runs them (wasmplc-server's
// wasm-tool/, in Wasmtime): the files the browser runs, in one folder.
//
//   node tools/server-tools.mjs <build> <out>
//
//   <build>: cc, iecf, mpy-cross, mpy-cross-legacy, wasm-opt and wamrc .wasm
//            and sysroot.pack
//   <out>/cc.wasm, iecf.wasm, mpy-cross.wasm, wasm-opt.wasm
//   <out>/mpy-cross-legacy.wasm  not run by the server (Wasmtime runs only
//                                exnref): given to a browser without exnref
//                                (tools/toolchain-files.mjs)
//   <out>/wamrc-<release>.wasm   named by the WAMR it is, as the server picks one
//   <out>/zig/lib, zig/rt        what cc.wasm reads
//   <out>/identity.json          what each is, from pins.json
//
// Given to the server's package with WASM_TOOLS=<out> (packaging/build-deb.sh).
import { wamrPin } from "./wamr-pin.mjs";
import { zigVersion } from "./zig-version.mjs";
import { copyFileSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { addPack, newFs } from "../js/src/build.js";

const [from, out] = process.argv.slice(2);
if (!from || !out) throw new Error("node tools/server-tools.mjs <build> <out>");
const pins = JSON.parse(readFileSync(new URL("../pins.json", import.meta.url), "utf8"));
const wamrOfCore = wamrPin();
const wamr = wamrOfCore.tag.replace(/^WAMR-/, "");
rmSync(out, { recursive: true, force: true });
mkdirSync(out, { recursive: true });
for (const name of ["cc", "iecf", "mpy-cross", "mpy-cross-legacy", "wasm-opt"]) copyFileSync(join(from, `${name}.wasm`), join(out, `${name}.wasm`));
copyFileSync(join(from, "wamrc.wasm"), join(out, `wamrc-${wamr}.wasm`));
const fs = newFs();
addPack(fs, readFileSync(join(from, "sysroot.pack")));
for (const [path, bytes] of fs.files) {
  mkdirSync(join(out, dirname(path)), { recursive: true });
  writeFileSync(join(out, path), bytes);
}
const identity = {
  cc: { compiler: "zig", version: zigVersion() },
  iecf: { compiler: "iecf", commit: pins.iecf.revision },
  "mpy-cross": { compiler: "micropython", commit: pins.micropython.revision },
  "mpy-cross-legacy": { compiler: "micropython", commit: pins.micropython.revision },
  "wasm-opt": { compiler: "binaryen", version: pins.binaryen.version },
  wamrc: { compiler: "wamrc", version: wamr, commit: wamrOfCore.revision },
};
writeFileSync(join(out, "identity.json"), JSON.stringify(identity, null, 2) + "\n");
