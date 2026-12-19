// MicroPython's checker: MicroPython's own compiler (micropython/ in this
// repository), so a program shows the error the build would give, on its
// line, before Build is pressed. Each check runs in a fresh instance.
//
//   import { checkMicroPython } from "@wasmplc/browser-toolchain/micropython";
//   checkMicroPython(module, text);   // -> [{ file, line, column, severity, message }]
import { runWasi } from "./wasi.js";

/**
 * @param {WebAssembly.Module} module the compiled checker
 * @param {string} text the program
 * @param {string} [name] its file name, as the build names it
 */
export function checkMicroPython(module, text, name = "main.py") {
  const { code, stderr } = runWasi(module, [name], { [name]: text });
  if (code === 0) return [];
  // Traceback (most recent call last):
  //   File "main.py", line 3
  // SyntaxError: invalid syntax
  const lines = stderr.trim().split("\n");
  const where = /File "([^"]*)", line (\d+)/.exec(stderr);
  return [
    {
      file: where ? where[1] : name,
      line: where ? Number(where[2]) : 1,
      column: 1,
      severity: "error",
      message: lines[lines.length - 1] || "The program does not compile.",
    },
  ];
}
