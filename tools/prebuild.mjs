// The build, run here in Node from what build.sh made: an ST program and a
// Python program built and run (no imports, init, scans), and
// the objects the builds kept - the Python VM's, the ST programs' libm -
// packed as objects.pack: a build that starts with them compiles only the
// program. They are made by the same tools from the same sources pack, so
// their names (the build's keys) are the ones the build looks for.
//
//   node tools/prebuild.mjs <dir>   reads <dir>/{wasmplc-build,cc,iecf,
//                                   mpy-cross,mpy-cross-legacy}.wasm,
//                                   binaryen.js or, where
//                                   that is not, wasm-opt.wasm,
//                                   sysroot.pack and sources.pack; writes
//                                   <dir>/objects.pack
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { build, newFs, addPack } from "../js/src/build.js";
import { pack } from "./pack.mjs";

const dir = process.argv[2];
const mod = (name) => new WebAssembly.Module(readFileSync(join(dir, name)));
const tools = { build: mod("wasmplc-build.wasm"), cc: mod("cc.wasm"), iecf: mod("iecf.wasm"), mpyCross: mod("mpy-cross.wasm"),
  ...(existsSync(join(dir, "binaryen.js"))
    ? { binaryen: (await import(pathToFileURL(resolve(dir, "binaryen.js")))).default }
    : { wasmOpt: mod("wasm-opt.wasm") }) };
const fs = newFs();
for (const p of ["sysroot.pack", "sources.pack"]) addPack(fs, readFileSync(join(dir, p)));

const decoder = new TextDecoder();
let failed = 0;
const say = (ok, what) => {
  if (!ok) failed++;
  console.log(`${ok ? "ok  " : "FAIL"}  ${what}`);
};
// A browser without Wasm 3.0's exnref (Safari before 18.4) is given the
// legacy mpy-cross and builds its simulator's programs in the legacy form
// (the Workbench's build.ts): both are built here too, so that browser's
// first build is no slower and the pack holds its objects.
// A tools folder from before the legacy mpy-cross (2026-12-25) has none:
// then nothing of it is built, and that is said.
const legacyTools = existsSync(join(dir, "mpy-cross-legacy.wasm")) ? { ...tools, mpyCross: mod("mpy-cross-legacy.wasm") } : null;
function run(args, files, into = fs, using = tools) {
  for (const [k, v] of Object.entries(files)) into.files.set(`work/${k}`, new TextEncoder().encode(v));
  into.dirs.add("work");
  into.files.delete("work/program.wasm");
  const t = performance.now();
  const r = build(using, into, args);
  const s = ((performance.now() - t) / 1000).toFixed(1);
  if (r.code) console.log(r.stdout + r.stderr);
  return { r, s, wasm: into.files.get("work/program.wasm") };
}
function start(wasm, scans) {
  const x = new WebAssembly.Instance(new WebAssembly.Module(wasm), {}).exports;
  x.init();
  for (let i = 0; i < scans; i++) x.scan(10000);
  return x;
}

// ---- Structured Text ----
{
  const st = `PROGRAM main
VAR count : INT; END_VAR
count := count + 1;
END_PROGRAM
CONFIGURATION c RESOURCE r ON PLC TASK t(INTERVAL := T#10ms); PROGRAM p WITH t : main; END_RESOURCE END_CONFIGURATION
`;
  const { r, s, wasm } = run(["st", "/work/program.st", "-o", "/work/program.wasm", "--compiler", "iecf"], { "program.st": st });
  say(r.code === 0 && wasm, `an ST program builds (${s} s)`);
  if (wasm) {
    start(wasm, 5);
    say(true, "and runs");
  }
}

// ---- Python ----
const py = `count = 0
caught = 0


def check(n):
    if n % 3 == 0:
        raise ValueError(n)


def scan():
    global count, caught
    count += 1
    try:
        check(count)
    except ValueError:
        caught += 1
`;
const config = JSON.stringify({ config: { name: "c", resource: "r", tasks: [{ name: "t", interval_us: 10000, priority: 0 }], instances: [{ name: "i", pou: "main", task: "t" }] } });
const pyArgs = ["st", "/work/project.st", "-o", "/work/program.wasm", "--compiler", "iecf", "--config", "/work/wasmplc.json", "--py", "/work/main.py"];
const pyFiles = { "project.st": "", "main.py": py, "wasmplc.json": config };
for (const which of ["first", "second"]) {
  const { r, s, wasm } = run(pyArgs, pyFiles);
  const kept = /(\d+) reused/.exec(r.stdout)?.[1] ?? "0";
  say(r.code === 0 && wasm, `a Python program builds, ${which} time (${s} s, ${kept} objects kept)`);
  if (which === "second") say(Number(kept) > 100, "the second reuses the VM");
  if (wasm) {
    const x = start(wasm, 12);
    const globals = decoder.decode(new Uint8Array(x.memory.buffer, x.wasmplc_py_globals_offset(), x.wasmplc_py_globals()));
    say(/count=12\b/.test(globals) && /caught=4\b/.test(globals), "and runs: 12 scans, 4 exceptions caught");
  }
}

// ---- Python in the legacy exception form, with the legacy mpy-cross ----
const legacyArgs = [...pyArgs, "--exceptions", "legacy"];
if (!legacyTools) console.log("skip  no mpy-cross-legacy.wasm here: nothing built in the legacy exception form");
else {
  const { r, s, wasm } = run(legacyArgs, pyFiles, fs, legacyTools);
  say(r.code === 0 && wasm, `a Python program builds in the legacy exception form (${s} s)`);
  if (wasm) {
    say(!/exnref/.test(decoder.decode(wasm)), "and asks nothing of its runtime (no wasmplc.requires exnref)");
    const x = start(wasm, 12);
    const globals = decoder.decode(new Uint8Array(x.memory.buffer, x.wasmplc_py_globals_offset(), x.wasmplc_py_globals()));
    say(/count=12\b/.test(globals) && /caught=4\b/.test(globals), "and runs: 12 scans, 4 exceptions caught");
  }
}

// ---- debug builds: what stops at a statement, of both languages ----
{
  const st = "PROGRAM main\nVAR n : INT; END_VAR\nn := n + 1;\nEND_PROGRAM\nCONFIGURATION c RESOURCE r ON PLC TASK t(INTERVAL := T#10ms); PROGRAM p WITH t : main; END_RESOURCE END_CONFIGURATION\n";
  const made = run(["st", "/work/program.st", "-o", "/work/program.wasm", "--compiler", "iecf", "--py-debug"], { "program.st": st });
  say(made.r.code === 0 && made.wasm, `an ST program builds for the debugger (${made.s} s)`);
  const python = run([...pyArgs, "--py-debug"], pyFiles);
  say(python.r.code === 0 && python.wasm, `and a Python program (${python.s} s)`);
}

// ---- the kept objects ----
const prefix = "cache/wasmplc/reused-objects/";
const kept = Object.fromEntries([...fs.files].filter(([k]) => k.startsWith(prefix) && !k.slice(prefix.length).startsWith(".")));
const bytes = pack(kept);
writeFileSync(join(dir, "objects.pack"), bytes);
console.log(`objects.pack: ${Object.keys(kept).length} objects, ${bytes.length} bytes`);

// ---- as the browser starts: the three packs, nothing built yet ----
{
  const fresh = newFs();
  for (const p of ["sysroot.pack", "sources.pack", "objects.pack"]) addPack(fresh, readFileSync(join(dir, p)));
  const { r, s, wasm } = run(pyArgs, pyFiles, fresh);
  const reused = /(\d+) reused/.exec(r.stdout)?.[1] ?? "0";
  say(r.code === 0 && wasm && Number(reused) > 100, `with objects.pack, a first Python build compiles only the program (${s} s, ${reused} objects kept)`);
  if (legacyTools) {
    const legacy = run(legacyArgs, pyFiles, fresh, legacyTools);
    const legacyReused = /(\d+) reused/.exec(legacy.r.stdout)?.[1] ?? "0";
    say(legacy.r.code === 0 && legacy.wasm && Number(legacyReused) > 100, `and in the legacy form too (${legacy.s} s, ${legacyReused} objects kept)`);
  }
}
process.exit(failed ? 1 : 0);
