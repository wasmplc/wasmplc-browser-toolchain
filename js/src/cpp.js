// C++'s checker: clang's front end, at the LLVM release inside the build's
// zig (clang/ in this repository), with the options zig's clang gets for
// wasm32-wasi C++ (-std=c++20, no exceptions, no RTTI). Each check runs in a
// fresh instance. The standard headers a PLC program may include
// (clang/headers.txt), and the ones they pull in, are inside the checker; any
// other standard header is "not found".
//
//   import { checkCpp } from "@wasmplc/browser-toolchain/cpp";
//   checkCpp(module, { "main.cpp": text, "plc.h": header });   // -> [{ file, line, column, severity, message }]

import { runWasi } from "./wasi.js";
import { diagnosticsFrom } from "./c.js";

/**
 * @param {WebAssembly.Module} module the compiled checker
 * @param {Record<string, string>} files the program's files
 * @param {{ main?: string, options?: string[] }} [how] the file to check
 *   (main.cpp by default) and compiler options (-D, -I, -std)
 */
export function checkCpp(module, files, { main = "main.cpp", options = [] } = {}) {
  const { code, stderr } = runWasi(module, [...options, main], files);
  return diagnosticsFrom(stderr, code, main);
}
