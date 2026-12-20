// C++'s checker: clang's front end, at the LLVM release inside the pinned
// zig (clang/ in this repository), with the options zig's clang gets for
// wasm32-wasi C++ (-std=c++20, no exceptions, no RTTI). Each check runs in a
// fresh instance. The standard headers it carries
// (clang/headers.txt), and the ones they pull in, are inside the checker; any
// other standard header is "not found".
//
// A program's leading #include <...> lines are precompiled once and kept
// (as clangd keeps a preamble): while they stay the same, a check parses
// only the program, not the standard headers again. Only the program's own
// includes are in it, so a missing #include is still an error, as in zig.
//
//   import { checkCpp } from "@wasmplc/browser-toolchain/cpp";
//   checkCpp(module, { "main.cpp": text, "plc.h": header });   // -> [{ file, line, column, severity, message }]

import { runWasi } from "./wasi.js";
import { diagnosticsFrom } from "./c.js";

// the last precompiled leading includes: { module, text, pch }
let kept = null;

// How many of the source's first lines are its leading #include <...>
// lines, with blank lines and // comments among them; 0 if none includes.
function leadingIncludes(lines) {
  let n = 0;
  let includes = false;
  for (const line of lines) {
    const t = line.trim();
    if (/^#\s*include\s*<[^>]+>\s*(\/\/.*)?$/.test(t)) includes = true;
    else if (t !== "" && !t.startsWith("//")) break;
    n++;
  }
  return includes ? n : 0;
}

/**
 * @param {WebAssembly.Module} module the compiled checker
 * @param {Record<string, string>} files the program's files
 * @param {{ main?: string, options?: string[] }} [how] the file to check
 *   (main.cpp by default) and compiler options (-D, -I, -std)
 */
export function checkCpp(module, files, { main = "main.cpp", options = [] } = {}) {
  const text = files[main];
  // with options, the precompiled header would have to be built with them too
  if (typeof text === "string" && options.length === 0) {
    const lines = text.split("\n");
    const n = leadingIncludes(lines);
    if (n > 0) {
      const head = lines.slice(0, n).join("\n") + "\n";
      if (!kept || kept.module !== module || kept.text !== head) {
        const r = runWasi(module, ["--make-pch", "/leading.pch", "leading.h"], { "leading.h": head });
        kept = r.code === 0 && r.out["leading.pch"] ? { module, text: head, pch: r.out["leading.pch"] } : null;
      }
      if (kept) {
        // the same lines, those already parsed blank
        const rest = lines.map((l, i) => (i < n ? "" : l)).join("\n");
        const { code, stderr } = runWasi(module, ["-include-pch", "/leading.pch", main],
          { ...files, [main]: rest, "leading.h": head, "leading.pch": kept.pch });
        return diagnosticsFrom(stderr, code, main);
      }
      // a leading include that fails: the whole check says so, as zig would
    }
  }
  const { code, stderr } = runWasi(module, [...options, main], files);
  return diagnosticsFrom(stderr, code, main);
}
