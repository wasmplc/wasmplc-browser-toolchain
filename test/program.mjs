// A program built in the browser against the native build of the same files:
// the same bytes, for Structured Text and for MicroPython. Both are given
// one SOURCE_DATE_EPOCH, the time a program carries.
//
//   WASMPLC_BUILD=<native wasmplc-build> node test/program.mjs <dir> <binaryen.js>
//     <dir>: build.sh's target/checkers/build - wasmplc-build, cc, iecf and
//     mpy-cross .wasm, sysroot.pack, sources.pack
//
// The native build takes its tools from its own variables (WASMPLC_ZIG,
// WASMPLC_IECF_BIN, WASMPLC_MPY_CROSS or _MPY_DIR, WASMPLC_WASM_OPT), each
// at the version in pins.json, and must be of the same commit as the .wasm.
import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { addPack, build, newFs } from "../js/src/build.js";

const [dir, binaryenPath] = process.argv.slice(2);
const native = process.env.WASMPLC_BUILD;
if (!dir || !binaryenPath || !native) throw new Error("WASMPLC_BUILD=<native wasmplc-build> node test/program.mjs <dir> <binaryen.js>");
const mod = (name) => new WebAssembly.Module(readFileSync(join(dir, name)));
const tools = {
  build: mod("wasmplc-build.wasm"), cc: mod("cc.wasm"), iecf: mod("iecf.wasm"), mpyCross: mod("mpy-cross.wasm"),
  binaryen: (await import(pathToFileURL(resolve(binaryenPath)))).default,
};
const packs = ["sysroot.pack", "sources.pack"].map((p) => readFileSync(join(dir, p)));
const SOURCE_DATE_EPOCH = "1767225600";

const ST = `PROGRAM main
VAR count : INT; level : REAL; END_VAR
count := count + 1;
level := SIN(INT_TO_REAL(count)) * 10.0;
END_PROGRAM
CONFIGURATION c RESOURCE r ON PLC TASK t(INTERVAL := T#10ms); PROGRAM p WITH t : main; END_RESOURCE END_CONFIGURATION
`;
const PY = `count = 0
caught = 0


def scan():
    global count, caught
    count += 1
    try:
        if count % 3 == 0:
            raise ValueError(count)
    except ValueError:
        caught += 1
`;
const config = JSON.stringify({ config: { name: "c", resource: "r", tasks: [{ name: "t", interval_us: 10000, priority: 0 }], instances: [{ name: "i", pou: "main", task: "t" }] } });
const PROGRAMS = {
  "Structured Text": { files: { "program.st": ST }, args: (at) => [at("program.st")] },
  MicroPython: {
    files: { "program.st": "", "main.py": PY, "wasmplc.json": config },
    args: (at) => [at("program.st"), "--config", at("wasmplc.json"), "--py", at("main.py")],
  },
  // Wasm 3.0's exceptions are the default since 2026-12-22; a project may
  // still choose the legacy form.
  "MicroPython, legacy exceptions": {
    files: { "program.st": "", "main.py": PY, "wasmplc.json": config },
    args: (at) => [at("program.st"), "--config", at("wasmplc.json"), "--py", at("main.py"), "--exceptions", "legacy"],
  },
};

let failed = 0;
for (const [what, { files, args }] of Object.entries(PROGRAMS)) {
  const work = mkdtempSync(join(tmpdir(), "program-test-"));
  try {
    for (const [name, text] of Object.entries(files)) writeFileSync(join(work, name), text);
    const onDisk = (name) => join(work, name);
    execFileSync(native, ["st", ...args(onDisk), "-o", onDisk("out.wasm"), "--compiler", "iecf"], { env: { ...process.env, SOURCE_DATE_EPOCH }, stdio: ["ignore", "ignore", "inherit"] });
    const theirs = readFileSync(onDisk("out.wasm"));

    const fs = newFs();
    for (const p of packs) addPack(fs, p);
    fs.dirs.add("work");
    for (const [name, text] of Object.entries(files)) fs.files.set(`work/${name}`, new TextEncoder().encode(text));
    const inMemory = (name) => `/work/${name}`;
    const r = build(tools, fs, ["st", ...args(inMemory), "-o", "/work/out.wasm", "--compiler", "iecf"], { env: { SOURCE_DATE_EPOCH } });
    const ours = fs.files.get("work/out.wasm");
    if (r.code || !ours) {
      failed++;
      console.log(`FAIL  ${what}: the browser's build failed\n${r.stdout}${r.stderr}`);
    } else if (Buffer.compare(theirs, ours)) {
      failed++;
      let at = 0;
      while (theirs[at] === ours[at]) at++;
      console.log(`FAIL  ${what}: ${ours.length} bytes in the browser, ${theirs.length} native, first differing at ${at}`);
    } else console.log(`ok    ${what}: ${ours.length} bytes, the native build's to the byte`);
  } finally {
    rmSync(work, { recursive: true, force: true });
  }
}
process.exit(failed ? 1 : 0);
