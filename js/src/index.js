// WasmPLC's checkers in the browser: one per language, each the compiler
// the build uses (or, for C and C++, the front ends inside the build's zig), built to
// WebAssembly and kept on the visitor's machine.
//
//   import { loadChecker } from "@wasmplc/browser-toolchain";
//   const manifest = await (await fetch("/checkers/manifest.json")).json();
//   const checker = await loadChecker(manifest, "micropython", { base: "/checkers/", server });
//   checker?.check({ "main.py": text });   // -> diagnostics, or null when it does not match the server
import { cachedResponse } from "./cache.js";
import { identityOf, sameCompiler } from "./identity.js";
import { load as loadIecf } from "./iecf.js";
import { checkMicroPython } from "./micropython.js";
import { checkC } from "./c.js";
import { checkCpp } from "./cpp.js";
import { runWasi } from "./wasi.js";

export { cachedResponse, identityOf, sameCompiler, runWasi, loadIecf, checkMicroPython, checkC, checkCpp };

/**
 * Loads a checker named in a manifest (build.sh's dist/manifest.json),
 * through the cache. With `server` (the server's `{compiler, version,
 * commit?}` for that language) it returns null unless the checker's own
 * identity matches: the build is then the only judge.
 * @param {{ checkers: Record<string, { file: string }> }} manifest
 * @param {"iecf" | "micropython" | "c" | "cpp"} name
 * @param {{ base?: string, server?: { compiler: string, version: string, commit?: string } }} [how]
 */
export async function loadChecker(manifest, name, { base = "", server } = {}) {
  const entry = manifest.checkers[name];
  if (!entry) throw new Error(`no checker '${name}'`);
  const module = await WebAssembly.compileStreaming(await cachedResponse(name, base + entry.file));
  const identity = identityOf(module);
  if (server && !sameCompiler(identity, server)) return null;
  if (name === "iecf") {
    const iecf = await loadIecf(module);
    return { identity, check: (files, options) => iecf.check(Object.entries(files).map(([n, text]) => ({ name: n, text })), options) };
  }
  if (name === "micropython") {
    return { identity, check: (files) => Object.entries(files).flatMap(([n, text]) => checkMicroPython(module, text, n)) };
  }
  if (name === "cpp") {
    return { identity, check: (files, options) => checkCpp(module, files, options) };
  }
  return { identity, check: (files, options) => checkC(module, files, options) };
}
