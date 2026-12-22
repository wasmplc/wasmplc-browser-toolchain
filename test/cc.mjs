// The browser's `zig cc` (clang/cc.wasm) against the pinned zig itself:
// for each profile, files compiled and linked both ways must give the same
// bytes. The sources are a C file of each kind wasmplc-build compiles: the
// MicroPython VM's (wasm32-wasi, -Os -g) and a freestanding one (-O2); and
// C++ with standard headers.
//
//   ZIG=<pinned zig> node test/cc.mjs <cc.wasm> <rt dir> [MPY embed dir]
import { readFileSync, readdirSync, statSync, writeFileSync, mkdtempSync, rmSync } from "node:fs";
import { execFileSync } from "node:child_process";
import { tmpdir } from "node:os";
import { dirname, join, relative } from "node:path";
import { runWasi } from "../js/src/wasi.js";

const [ccPath, rtDir, embed = join(import.meta.dirname, "../../wasmplc-server/toolchain/mpy/micropython_embed")] = process.argv.slice(2);
const zig = process.env.ZIG;
if (!zig) throw new Error("ZIG=<the pinned zig>");
const lib = join(dirname(zig), "lib");
const cc = new WebAssembly.Module(readFileSync(ccPath));
const FEATURES = "-mcpu=mvp+bulk_memory+sign_ext+mutable_globals+nontrapping_fptoint+multivalue";
const HEAP_BOUNDS = ["-Wl,--export=__heap_base", "-Wl,--export=__data_end"];

// Every file under dir, keyed under prefix.
function tree(dir, prefix, into = {}) {
  for (const name of readdirSync(dir)) {
    const p = join(dir, name);
    if (statSync(p).isDirectory()) tree(p, `${prefix}/${name}`, into);
    else into[`${prefix}/${name}`] = readFileSync(p);
  }
  return into;
}
const zigFiles = {};
for (const d of ["include", "libc/include/wasm-wasi-musl", "libc/include/generic-musl"]) tree(join(lib, d), `zig/lib/${d}`, zigFiles);
for (const name of readdirSync(rtDir)) zigFiles[`zig/rt/${name}`] = readFileSync(join(rtDir, name));
// the C++ checker's standard headers, as the sysroot pack has them
const headersInc = join(import.meta.dirname, "../clang/build/gen/headers.inc");
for (const [, path] of readFileSync(headersInc, "utf8").matchAll(/^\s*\{"\/zig\/lib\/([^"]+)"/gm))
  zigFiles[`zig/lib/${path}`] = readFileSync(join(lib, path));

const work = mkdtempSync(join(tmpdir(), "cc-test-"));
let failed = 0;
const say = (ok, what, extra = "") => {
  if (!ok) failed++;
  console.log(`${ok ? "ok  " : "FAIL"}  ${what}${extra ? "  " + extra : ""}`);
};

// The same `zig cc` call both ways, in `work` (real) and at "/" (cc.wasm,
// given the same files at the same relative paths).
function both(args, files, output) {
  for (const [p, data] of Object.entries(files)) {
    const real = join(work, p);
    execFileSync("mkdir", ["-p", dirname(real)]);
    writeFileSync(real, data);
  }
  const t0 = performance.now();
  // cc.wasm compiles at "/": so does zig here, as the objects name it.
  const at = args.includes("-c") ? ["-fdebug-compilation-dir=/", "-fcoverage-compilation-dir=/"] : [];
  // a C++ call starts with "c++": `zig c++`
  execFileSync(zig, [...(args[0] === "c++" ? [] : ["cc"]), ...args, ...at], { cwd: work, stdio: ["ignore", "ignore", "inherit"] });
  const tZig = performance.now() - t0;
  const t1 = performance.now();
  const r = runWasi(cc, args, { ...zigFiles, ...files }, { root: true });
  const tCc = performance.now() - t1;
  const mine = r.out[output];
  if (process.env.KEEP && mine) writeFileSync(join(work, output + ".mine"), mine);
  return { theirs: readFileSync(join(work, output)), mine, r, ms: `zig ${tZig.toFixed(0)} ms, cc.wasm ${tCc.toFixed(0)} ms` };
}

// A wasm file without its DWARF sections (.debug_*, and an object's
// relocations for them): they name where zig's headers are, which is not the
// same here and in cc.wasm.
function withoutDwarf(bytes) {
  const b = Buffer.from(bytes);
  const parts = [b.subarray(0, 8)];
  let at = 8;
  const leb = () => {
    let v = 0, shift = 0, byte;
    do { byte = b[at++]; v |= (byte & 0x7f) << shift; shift += 7; } while (byte & 0x80);
    return v >>> 0;
  };
  while (at < b.length) {
    const start = at;
    const id = b[at++];
    const size = leb();
    const body = at;
    at = body + size;
    if (id === 0) {
      const p = at; at = body;
      const n = leb();
      const name = b.toString("utf8", at, at + n);
      at = p;
      if (name.startsWith(".debug") || name.startsWith("reloc..debug")) continue;
    }
    parts.push(b.subarray(start, at));
  }
  return Buffer.concat(parts);
}
const same = (a, b) => a && b && Buffer.compare(withoutDwarf(a), withoutDwarf(b)) === 0;

// ---- freestanding (a program without Python) ----
const st = `
static const char text[] = "counter";
int counter, limit = 10;
unsigned long long t;
__attribute__((export_name("scan"))) void scan(void) {
  if (++counter >= limit) counter = 0;
  t += counter * 3ull;
  for (int i = 0; i < (int)sizeof text; i++) t ^= text[i];
}
`;
{
  const r = both(["--target=wasm32-freestanding", "-O2", FEATURES, "-c", "-Iinc", "-DLIMIT=3", "prog.c", "-o", "prog.o"], { "prog.c": st, "inc/x.h": "" }, "prog.o");
  say(same(r.theirs, r.mine), "freestanding compile, the same object", r.ms + (r.r.code ? `\n${r.r.stderr}` : ""));
  const l = both([`--target=wasm32-freestanding`, FEATURES, "-nostdlib", "-Wl,--no-entry", "-Wl,--strip-all", "-Wl,-z,stack-size=32768", "-o", "prog.wasm", "prog.o"], { "prog.o": r.theirs }, "prog.wasm");
  say(same(l.theirs, l.mine), "freestanding link, the same program", l.ms + (l.r.code ? `\n${l.r.stderr}` : ""));
}

// ---- a debug build: freestanding, the names kept ----
{
  const r = both(["--target=wasm32-freestanding", "-O2", FEATURES, "-c", "prog.c", "-o", "prog.o"], { "prog.c": st }, "prog.o");
  const l = both([`--target=wasm32-freestanding`, FEATURES, "-nostdlib", "-Wl,--no-entry", "-Wl,-z,stack-size=32768", "-o", "prog.wasm", "prog.o"], { "prog.o": r.theirs }, "prog.wasm");
  say(same(l.theirs, l.mine), "debug link (names kept), the same program", l.ms + (l.r.code ? `\n${l.r.stderr}` : ""));
}

// ---- both links as wasmplc-build makes them since 2026-12-21: an iecf
// program's 8 KB stack, and the heap's bounds exported ----
for (const names of [[], ["-Wl,--strip-all"]]) {
  const r = both(["--target=wasm32-freestanding", "-O2", FEATURES, "-c", "prog.c", "-o", "prog.o"], { "prog.c": st }, "prog.o");
  const l = both([`--target=wasm32-freestanding`, FEATURES, "-nostdlib", "-Wl,--no-entry", ...names, "-Wl,-z,stack-size=8192", ...HEAP_BOUNDS, "-o", "prog.wasm", "prog.o"], { "prog.o": r.theirs }, "prog.wasm");
  say(same(l.theirs, l.mine), `link with the heap's bounds${names.length ? "" : " (names kept)"}, the same program`, l.ms + (l.r.code ? `\n${l.r.stderr}` : ""));
}

// ---- C++, with standard headers, linked freestanding ----
{
  const cpp = `#include <array>
#include <algorithm>
#include <cstdint>
struct OnDelay { uint32_t t = 0; bool q = false; void run(bool in, uint32_t dt, uint32_t pt) { t = in ? std::min(t + dt, pt) : 0; q = in && t >= pt; } };
static OnDelay timers[2];
std::array<int, 4> steps{1, 2, 3, 4};
extern "C" __attribute__((export_name("scan"))) int scan(int dt) { timers[0].run(dt > 0, dt, 500); return timers[0].q + *std::max_element(steps.begin(), steps.end()); }
`;
  const r = both(["c++", "--target=wasm32-wasi", "-O2", FEATURES, "-fno-exceptions", "-fno-rtti", "-c", "prog.cpp", "-o", "cpp.o"], { "prog.cpp": cpp }, "cpp.o");
  say(same(r.theirs, r.mine), "C++ compile (zig c++), the same object", r.ms + (r.r.code ? `\n${r.r.stderr}` : ""));
}

// ---- the MicroPython VM, as a build with Python tasks compiles it ----
{
  const mpy = join(import.meta.dirname, "../../wasmplc-server/toolchain/mpy");
  const files = {};
  for (const [k, v] of Object.entries(tree(embed, "embed"))) if (k.endsWith(".h")) files[k] = v;
  for (const d of ["", "eh"]) for (const name of readdirSync(join(mpy, d))) if (name.endsWith(".h")) files[`mpy/${d ? d + "/" : ""}${name}`] = readFileSync(join(mpy, d, name));
  for (const src of ["py/vm.c", "py/objstr.c", "py/gc.c"]) {
    files[`embed/${src}`] = readFileSync(join(embed, src));
    const o = src.replace(/\//g, "_").replace(/\.c$/, ".o");
    const r = both(["--target=wasm32-wasi", "-Os", "-g", "-DNDEBUG", "-DWASMPLC_HAS_PY", "-mexception-handling", "-mllvm", "-wasm-enable-sjlj", "-mllvm", "-wasm-use-legacy-eh=false", "-DWASMPLC_PY_STACK_LIMIT=24576", "-c", "-Impy/eh", "-Impy", "-Iembed", "-Iembed/port", `embed/${src}`, "-o", o], files, o);
    say(same(r.theirs, r.mine), `VM compile ${src}, the same object`, r.ms + (r.r.code ? `\n${r.r.stderr.slice(0, 2000)}` : ""));
  }
}

// ---- wasm32-wasi with Python tasks (setjmp/longjmp as wasm exceptions) ----
// A longjmp out of a recursion, with the runtime a Python build links
// (wasmplc-server's mpy/eh); the linked program must also give its answer.
// In both forms: Wasm 3.0's (try_table, exnref; the default) and the legacy.
const EXNREF = ["-mllvm", "-wasm-use-legacy-eh=false"];
for (const [form, extra] of [["exnref", EXNREF], ["legacy", []]]) {
  const eh = join(import.meta.dirname, "../../wasmplc-server/toolchain/mpy/eh");
  const files = {
    "eh/setjmp.h": readFileSync(join(eh, "setjmp.h")),
    "wasm_eh_sjlj.c": readFileSync(join(eh, "wasm_eh_sjlj.c")),
    "sjlj.c": `#include "setjmp.h"
static jmp_buf top;
static int depth;
static void inner(int n) { if (n > 3) longjmp(top, n); inner(n + 1); depth = n; }
__attribute__((export_name("run"))) int run(void) {
  int r = setjmp(top);
  if (r == 0) inner(0);
  return r + depth;
}
`,
  };
  const flags = ["--target=wasm32-wasi", "-Os", "-g", "-DNDEBUG", "-mexception-handling", "-mllvm", "-wasm-enable-sjlj", ...extra, "-c", "-Ieh"];
  const objects = {};
  for (const c of ["sjlj.c", "wasm_eh_sjlj.c"]) {
    const o = c.replace(/\.c$/, ".o");
    const r = both([...flags, c, "-o", o], files, o);
    say(same(r.theirs, r.mine), `exceptions (${form}) compile ${c}, the same object`, r.ms + (r.r.code ? `\n${r.r.stderr.slice(0, 2000)}` : ""));
    objects[o] = r.theirs;
  }
  const l = both(["--target=wasm32-wasi", "-lc", "-mexec-model=reactor", "-Wl,--no-entry", "-Wl,--export-dynamic", "-Wl,-z,stack-size=32768", "-o", "sjlj.wasm", ...Object.keys(objects)], objects, "sjlj.wasm");
  say(same(l.theirs, l.mine), `exceptions (${form}) link, the same program`, l.ms + (l.r.code ? `\n${l.r.stderr}` : ""));
  if (l.mine) {
    const wasi = new Proxy({}, { get: () => () => 0 });
    const got = new WebAssembly.Instance(new WebAssembly.Module(l.mine), { wasi_snapshot_preview1: wasi }).exports.run();
    say(got === 4, `exceptions (${form}) program: longjmp lands in setjmp`, `run() = ${got}`);
  }
}

// ---- refused ----
{
  const r = runWasi(cc, ["--target=wasm32-wasi", "-O3", "-c", "a.c", "-o", "a.o"], { "a.c": "" }, { root: true });
  say(r.code === 2 && /no zig command/.test(r.stderr), "a call no profile has is refused", r.stderr.trim());
}
if (!process.env.KEEP) rmSync(work, { recursive: true }); else console.log(work);
console.log(failed ? `\n${failed} failed` : "\ncc.wasm agrees with zig cc");
process.exit(failed ? 1 : 0);
