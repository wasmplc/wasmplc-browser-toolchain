// A program built in the browser: wasmplc-build itself, built for WASI, on
// a file system in memory, running the tools it calls - zig cc, iecf,
// mpy-cross - as their WebAssembly builds on the same files, and wasm-opt
// as Binaryen's own library (wasm-opt.js). wasmplc-build asks for each tool
// through the `wasmplc_host` import.
//
// With SOURCE_DATE_EPOCH in `env` (seconds since 1970) the module carries
// that time, and is byte for byte the one the native wasmplc-build makes of
// the same files with the same SOURCE_DATE_EPOCH (test/program.mjs).
//
// With `tools.wamrc` it also makes the controller's own machine code of one:
//   build(tools, fs, ["aot", "/work/p.wasm", "--aot-target", "esp32s3", "-o", "/work/p.aot"]);
// byte for byte the native wamrc's (test/aot.mjs). Not for the target
// "host": there is no such machine in a browser.
//
//   const fs = newFs();          // the toolchain's files, then the program's
//   addTree(fs, "zig/lib", files) ...
//   const { code, stdout, stderr } = build(tools, fs, ["st", "/work/p.st", "-o", "/work/p.wasm", ...]);
//   fs.files.get("work/p.wasm")
//
// The layout it expects (each tool reads its files at these paths):
//   /zig/lib/...                  zig's headers (gen-cc.mjs's cc reads them)
//   /zig/rt/...                   the C runtime zig links (gen-cc.mjs's rt/)
//   /bin/zig, iecf, mpy-cross, wasm-opt   empty: wasmplc-build checks its
//                                 tools are there (the host runs them)
//   /src/wasmplc-toolchain/wasmplc-build the C the build compiles beside a program
//   /src/wasmplc-toolchain/modkit      its libm and printf
import { newFs, runWasi } from "./wasi.js";
import { wasmOpt } from "./wasm-opt.js";

export { newFs };

/** zig's version, as `zig version` says it: the version the cc tool is of. */
const ZIG_VERSION = "0.17.1";

/**
 * @typedef {{ build: WebAssembly.Module, cc: WebAssembly.Module, iecf: WebAssembly.Module,
 *   mpyCross?: WebAssembly.Module, binaryen?: any, wasmOpt?: WebAssembly.Module, wamrc?: WebAssembly.Module }} Tools
 *   wasmplc-build, the browser's zig cc (clang/cc.wasm), iecf's compiler,
 *   and for Python programs mpy-cross and Binaryen (the default export of
 *   the release's binaryen .js file) or wasmOpt, the command itself
 *   (tools/wasm-opt.sh, what a server runs); wamrc for .aot files
 */

/**
 * Put files in a file system, under a directory.
 * @param {ReturnType<typeof newFs>} fs
 * @param {string} dir
 * @param {Record<string, Uint8Array | string>} files path below dir -> bytes
 */
export function addTree(fs, dir, files) {
  const enc = new TextEncoder();
  for (const [path, data] of Object.entries(files)) {
    const full = `${dir}/${path}`.replace(/^\/+/, "");
    fs.files.set(full, typeof data === "string" ? enc.encode(data) : data);
    const parts = full.split("/");
    for (let i = 1; i < parts.length; i++) fs.dirs.add(parts.slice(0, i).join("/"));
  }
}

/**
 * Put a pack's files in a file system (tools/pack.mjs makes packs: the
 * sysroot, the sources, the prebuilt Python VM).
 * @param {ReturnType<typeof newFs>} fs
 * @param {Uint8Array} bytes the pack
 */
export function addPack(fs, bytes) {
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  if (new TextDecoder().decode(bytes.subarray(0, 4)) !== "WPK1") throw new Error("not a pack");
  const n = view.getUint32(4, true);
  const index = JSON.parse(new TextDecoder().decode(bytes.subarray(8, 8 + n)));
  let at = 8 + n;
  const files = {};
  for (const [path, size] of index) {
    files[path] = bytes.subarray(at, at + size);
    at += size;
  }
  addTree(fs, "", files);
}

/**
 * Run wasmplc-build with `args`, as on the command line.
 * @param {Tools} tools
 * @param {ReturnType<typeof newFs>} fs
 * @param {string[]} args
 * @param {{ env?: Record<string, string>, log?: (line: string) => void, onOutput?: (text: string) => void }} [how]
 *   env: more variables for wasmplc-build; log: each tool run, as it starts;
 *   onOutput: what wasmplc-build says, as it says it
 * @returns {{ code: number, stdout: string, stderr: string }}
 */
export function build(tools, fs, args, { env = {}, log, onOutput } = {}) {
  const enc = new TextEncoder();
  addTree(fs, "bin", { zig: "", iecf: "", "mpy-cross": "", "wasm-opt": "", wamrc: "" });

  // One program run for wasmplc-build: its answer, as process.rs reads it.
  const run = (request) => {
    const [program, ...rest] = request.argv;
    const name = program.split("/").pop();
    const tool = (module, argv) => {
      log?.(`${name} ${argv.join(" ")}`);
      const env = Object.fromEntries(Object.entries(request.env ?? {}).filter(([, v]) => v !== null));
      const r = runWasi(module, argv, {}, { fs, root: true, name, env });
      return { code: r.code, stdout: r.stdout, stderr: r.stderr };
    };
    if (name === "zig" && rest[0] === "version") return { code: 0, stdout: `${ZIG_VERSION}\n`, stderr: "" };
    if (name === "zig" && rest[0] === "cc") return tool(tools.cc, rest.slice(1));
    if (name === "iecf") return tool(tools.iecf, rest);
    if (name === "mpy-cross" && tools.mpyCross) return tool(tools.mpyCross, rest);
    if (name === "wamrc" && tools.wamrc) return tool(tools.wamrc, rest);
    if (name === "wasm-opt" && tools.wasmOpt) return tool(tools.wasmOpt, rest);
    if (name === "wasm-opt") {
      log?.(`wasm-opt ${rest.join(" ")}`);
      return wasmOpt(rest, fs, tools.binaryen);
    }
    return { error: `${program}: no such tool in the browser` };
  };

  let answer = new Uint8Array(0);
  const host = ({ u8, str }) => ({
    wasmplc_host: {
      run(ptr, len) {
        answer = enc.encode(JSON.stringify(run(JSON.parse(str(ptr, len)))));
        return answer.length;
      },
      answer(at) {
        u8().set(answer, at);
      },
    },
  });

  const r = runWasi(tools.build, args, {}, {
    fs,
    root: true,
    name: "wasmplc-build",
    onOutput,
    imports: host,
    env: {
      HOME: "/home",
      XDG_CACHE_HOME: "/cache",
      TMPDIR: "/tmp",
      WASMPLC_ZIG: "/bin/zig",
      WASMPLC_IECF_BIN: "/bin/iecf",
      WASMPLC_MPY_CROSS: "/bin/mpy-cross",
      WASMPLC_WASM_OPT: "/bin/wasm-opt",
      WASMPLC_WAMRC_BIN: "/bin/wamrc",
      WASMPLC_TOOLCHAIN_DIR: "/src/wasmplc-toolchain/wasmplc-build",
      ...env,
    },
    dirs: ["home", "cache", "tmp"],
  });
  return { code: r.code, stdout: r.stdout, stderr: r.stderr };
}
