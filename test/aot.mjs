// A program compiled for a controller by wamrc.wasm, as the browser runs it,
// against the native wamrc: the same bytes.
//
//   WASMPLC_WAMRC_BIN=<native wamrc> WASMPLC_BUILD=<native wasmplc-build>
//     node test/aot.mjs <dir> <program.wasm>...
//     <dir>: build.sh's target/checkers/build - wasmplc-build and wamrc .wasm
//
// Both wasmplc-build must be of one commit, both wamrc of pins.json's.
import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, join } from "node:path";
import { build, newFs } from "../js/src/build.js";

const [dir, ...programs] = process.argv.slice(2);
const native = process.env.WASMPLC_BUILD;
if (!dir || !programs.length || !native || !process.env.WASMPLC_WAMRC_BIN)
  throw new Error("WASMPLC_WAMRC_BIN=... WASMPLC_BUILD=... node test/aot.mjs <dir> <program.wasm>...");
const mod = (name) => new WebAssembly.Module(readFileSync(join(dir, name)));
const tools = { build: mod("wasmplc-build.wasm"), wamrc: mod("wamrc.wasm") };
const TARGETS = ["esp32s3", "stm32f7_fpu", "rp2040"];

let failed = 0;
const work = mkdtempSync(join(tmpdir(), "aot-test-"));
for (const program of programs)
  for (const target of TARGETS) {
    const what = `${basename(program)} for ${target}`;
    const onDisk = join(work, "p.aot");
    execFileSync(native, ["aot", program, "--aot-target", target, "-o", onDisk], { stdio: ["ignore", "ignore", "inherit"] });
    const theirs = readFileSync(onDisk);
    const fs = newFs();
    fs.dirs.add("work");
    fs.files.set("work/p.wasm", readFileSync(program));
    const start = performance.now();
    const r = build(tools, fs, ["aot", "/work/p.wasm", "--aot-target", target, "-o", "/work/p.aot"]);
    const seconds = ((performance.now() - start) / 1000).toFixed(1);
    const ours = fs.files.get("work/p.aot");
    const same = !r.code && ours && !Buffer.compare(theirs, ours);
    if (!same) failed++;
    console.log(same ? `ok    ${what}: ${ours.length} bytes, the native wamrc's to the byte (${seconds} s)`
      : `FAIL  ${what}: ${ours ? `${ours.length} bytes against ${theirs.length}` : `${r.stdout}${r.stderr}`}`);
  }
rmSync(work, { recursive: true });
process.exit(failed ? 1 : 0);
