// rustc.wasm (rust/build.sh) compiling a program, as in a browser: run by
// runWasiThreads (js/src/wasi.js), a worker per thread, its files in memory,
// laid out as its sysroot (bin/rustc, lib/rustlib/<target>) at "/".
//
//   [CC_WASM=<cc.wasm>] [WASM_LD=<wasm-ld>] [RUST_PACK=<rust.pack>] node test/rustc.mjs <rustc.wasm> <Rust checkout> [target]
//
// The Rust libraries for the target come from the checkout's stage-1
// sysroot (rust/bootstrap.toml), or from RUST_PACK (tools/pack.mjs: what
// a browser is given), and the program's object must be the same bytes as
// that stage-1 rustc's. With CC_WASM (clang/cc.wasm), the program
// is linked in WebAssembly too - C glue exporting its function, both through
// cc's wasm32-freestanding compile and link - and run; with WASM_LD, linked
// by it and run.
import { readFileSync, readdirSync, statSync, writeFileSync, mkdtempSync, mkdirSync, rmSync, existsSync } from "node:fs";
import { execFileSync } from "node:child_process";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { newFs, runWasi, runWasiThreads } from "../js/src/wasi.js";

const PROGRAM = `#![no_std]
#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! { loop {} }

#[unsafe(no_mangle)]
pub extern "C" fn step(a: i32, b: i32) -> i32 { a.wrapping_mul(3).wrapping_add(b) }
`;

const [rustcPath, rustDir, target = "wasm32-unknown-unknown"] = process.argv.slice(2);
const libs = join(rustDir, "build/x86_64-unknown-linux-gnu/stage1/lib/rustlib", target);
if (!existsSync(libs)) throw new Error(`no Rust libraries for ${target} at ${libs}`);
const rustc = readFileSync(rustcPath);

// Every file under dir, keyed under prefix.
function tree(dir, prefix, into = {}) {
  for (const name of readdirSync(dir)) {
    const p = join(dir, name);
    if (statSync(p).isDirectory()) tree(p, `${prefix}/${name}`, into);
    else into[`${prefix}/${name}`] = readFileSync(p);
  }
  return into;
}
// a pack (tools/pack.mjs): "WPK1", u32 index length, the index, the files
function unpack(bytes) {
  const n = bytes.readUInt32LE(4);
  let at = 8 + n;
  const files = {};
  for (const [path, size] of JSON.parse(bytes.subarray(8, 8 + n).toString())) files[path] = bytes.subarray(at, (at += size));
  return files;
}
const sysroot = process.env.RUST_PACK ? unpack(readFileSync(process.env.RUST_PACK)) : tree(libs, `lib/rustlib/${target}`);
// for WebAssembly, the features the Rust libraries and a program's C are
// built with (rust/bootstrap.toml.in, clang/gen-cc.mjs)
const CPU = target === "wasm32-unknown-unknown"
  ? ["-Ctarget-cpu=mvp", "-Ctarget-feature=+bulk-memory,+sign-ext,+mutable-globals,+nontrapping-fptoint,+multivalue"]
  : [];

let failed = false;
const check = (name, ok, detail = "") => {
  console.log(`${ok ? "ok  " : "FAIL"} ${name}${detail ? `  ${detail}` : ""}`);
  failed ||= !ok;
};

// rustc, its sysroot at "/": it finds that from argv[0], which must be a
// symbolic link at <sysroot>/bin/rustc (what it names doesn't matter), and
// looks for lib/rustlib from the working directory, "/" too.
// RUSTC_ICE=0: no crash-report file, whose name needs a process id.
async function run(args, fs = newFs()) {
  const t = performance.now();
  const r = await runWasiThreads(rustc, args, sysroot, {
    fs,
    root: true,
    name: "/bin/rustc",
    links: { "bin/rustc": "../lib" },
    env: { RUSTC_ICE: "0" },
  });
  return { ...r, ms: (performance.now() - t).toFixed(0) };
}

const v = await run(["-vV"]);
check("rustc -vV", v.code === 0 && /^host: wasm32-wasip1-threads$/m.test(v.stdout), `${v.ms} ms, ${v.stdout.split("\n")[0]}`);

const fs = newFs();
fs.files.set("program.rs", new TextEncoder().encode(PROGRAM));
const c = await run(["--target", target, "--crate-type", "staticlib", "-O", "-Ccodegen-units=1", ...CPU, "-o", "/program.a", "/program.rs"], fs);
const lib = c.out["program.a"];
check("compile to a staticlib", c.code === 0 && lib, lib ? `${c.ms} ms, ${lib.length} B` : c.stderr.trim().slice(0, 600));

if (lib) {
  const work = mkdtempSync(join(tmpdir(), "rustc-"));
  // the program's own object, from a staticlib
  const object = (a) => {
    const dir = mkdtempSync(join(work, "ar-"));
    const ar = join(dirname(process.env.WASM_LD ?? ""), "llvm-ar");
    execFileSync(existsSync(ar) ? ar : "ar", ["x", a], { cwd: dir });
    const name = readdirSync(dir).find((f) => f.startsWith("program."));
    return name && readFileSync(join(dir, name));
  };
  const mine = join(work, "program.a");
  writeFileSync(mine, lib);
  writeFileSync(join(work, "program.rs"), PROGRAM);
  // the same output name: it is part of what rustc hashes
  mkdirSync(join(work, "native"));
  const native = join(work, "native/program.a");
  execFileSync(join(rustDir, "build/x86_64-unknown-linux-gnu/stage1/bin/rustc"), ["--target", target, "--crate-type", "staticlib",
    "-O", "-Ccodegen-units=1", ...CPU, `--remap-path-prefix=${work}=`, "-o", native, join(work, "program.rs")]);
  const [a, b] = [object(mine), object(native)];
  check("the same object as the stage-1 rustc", a && b && a.equals(b), a ? `${a.length} B` : "");

  if (process.env.CC_WASM) {
    const cc = new WebAssembly.Module(readFileSync(process.env.CC_WASM));
    const FEATURES = "-mcpu=mvp+bulk_memory+sign_ext+mutable_globals+nontrapping_fptoint+multivalue";
    const glue = `int step(int, int);\n__attribute__((export_name("step"))) int plc_step(int a, int b) { return step(a, b); }\n`;
    const g = runWasi(cc, ["--target=wasm32-freestanding", "-O2", FEATURES, "-c", "glue.c", "-o", "glue.o"], { "glue.c": glue }, { root: true });
    const l = g.out["glue.o"] && runWasi(cc, ["--target=wasm32-freestanding", FEATURES, "-nostdlib", "-Wl,--no-entry", "-Wl,--strip-all",
      "-Wl,-z,stack-size=32768", "glue.o", "program.a", "-o", "program.wasm"], { "glue.o": g.out["glue.o"], "program.a": lib }, { root: true });
    const wasm = l?.out["program.wasm"];
    const got = wasm && new WebAssembly.Instance(new WebAssembly.Module(wasm)).exports.step(4, 5);
    check("linked by cc.wasm and run", got === 17, wasm ? `step(4, 5) = ${got}, ${wasm.length} B` : (g.stderr + (l?.stderr ?? "")).trim().slice(0, 400));
  }

  if (process.env.WASM_LD) {
    const wasm = join(work, "program.wasm");
    execFileSync(process.env.WASM_LD, ["--no-entry", "--export=step", "--gc-sections", mine, "-o", wasm]);
    const got = new WebAssembly.Instance(new WebAssembly.Module(readFileSync(wasm))).exports.step(4, 5);
    check("linked by wasm-ld and run", got === 17, `step(4, 5) = ${got}, ${readFileSync(wasm).length} B`);
  }

  if (process.env.KEEP) console.log(`kept ${work}`);
  else rmSync(work, { recursive: true, force: true });
}
process.exit(failed ? 1 : 0);
