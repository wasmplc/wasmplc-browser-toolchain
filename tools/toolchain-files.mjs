// What an engineering server gives a browser to build programs with
// (wasmplc-server's server/src/browser_tools.rs): a folder with each file
// under a name with its content's hash in it, and a manifest.
//
//   node --experimental-wasm-exnref tools/toolchain-files.mjs <server tools> \
//        <wasmplc-build.wasm> <out>
//
//   <server tools>: what tools/server-tools.mjs laid out
//   the two checkouts: the ones wasmplc-build.wasm and the server are of
//
// (The option: Wasm 3.0 exceptions are behind it in Node 22.)
//
// Run by the server's package (its packaging/build-deb.sh), so that the C
// compiled beside a program is that server's own. The compilers are links
// to <server tools>' files when <out> is beside them, as in the package:
// they are not there twice.
//
//   <out>/manifest.json   { "format": 1, "files": { "cc": { "file", "size", "sha256" }, ... } }
//
// format: the layout of the file system and the calls between the page and
// wasmplc-build (js/src/build.js); a change an older page cannot follow is
// a new number, and that page then builds on the server.
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, statSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, dirname, extname, join, relative, resolve } from "node:path";

const [tools, buildWasm, out] = process.argv.slice(2).map((path) => resolve(path));
if (!out) throw new Error("node tools/toolchain-files.mjs <server tools> <wasmplc-build.wasm> <out>");
// The C a build compiles beside a program is this repository's own.
const repo = new URL("..", import.meta.url).pathname;
const here = (name) => new URL(name, import.meta.url).pathname;
const node = (...args) => execFileSync(process.execPath, [...process.execArgv, ...args], { stdio: "inherit" });
// Among the server's tools, or in the package's own folder beside them.
const wamrc = [tools, join(dirname(tools), "wamrc")]
  .filter((folder) => existsSync(folder))
  .flatMap((folder) => readdirSync(folder).map((name) => join(folder, name)))
  .find((path) => /^wamrc-.*\.wasm$/.test(basename(path)));

// The compilers given to the browser. mpy-cross-legacy, for a browser
// without Wasm 3.0's exnref (Safari before 18.4), where the server's tools
// have it: tools/server-tools.mjs lays it out since 2026-12-25.
const compilers = ["cc", "iecf", "mpy-cross", "mpy-cross-legacy", "wasm-opt"].filter((name) => existsSync(join(tools, `${name}.wasm`)));

const work = mkdtempSync(join(tmpdir(), "toolchain-files-"));
try {
  for (const name of compilers) symlinkSync(join(tools, `${name}.wasm`), join(work, `${name}.wasm`));
  copyFileSync(buildWasm, join(work, "wasmplc-build.wasm"));
  node(here("pack.mjs"), join(work, "sysroot.pack"), `zig=${join(tools, "zig")}`);
  node(here("pack.mjs"), join(work, "sources.pack"), "--sources", repo);
  // Builds with them, which tests them, and keeps the compiled libraries.
  node(here("prebuild.mjs"), work);

  rmSync(out, { recursive: true, force: true });
  mkdirSync(out, { recursive: true });
  const files = {};
  const give = (name, path, linked) => {
    const bytes = readFileSync(path);
    const sha256 = createHash("sha256").update(bytes).digest("hex");
    const file = `${name}-${sha256.slice(0, 12)}${extname(path)}`;
    if (linked) symlinkSync(relative(out, path), join(out, file));
    else copyFileSync(path, join(out, file));
    files[name] = { file, size: statSync(path).size, sha256 };
  };
  const beside = dirname(out) === dirname(tools);
  for (const name of compilers) give(name, join(tools, `${name}.wasm`), beside);
  if (wamrc) give("wamrc", wamrc, beside);
  give("wasmplc-build", join(work, "wasmplc-build.wasm"), false);
  for (const name of ["sysroot", "sources", "objects"]) give(name, join(work, `${name}.pack`), false);
  writeFileSync(join(out, "manifest.json"), JSON.stringify({ format: 1, files }, null, 2) + "\n");
  console.log(`${basename(out)}: ${Object.keys(files).length} files`);
} finally {
  rmSync(work, { recursive: true, force: true });
}
