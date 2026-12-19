// wasm-opt for the build in the browser: the one call a --wasm-eh build makes
// (wasmplc-build's wasm_eh_pass), of which this
// does what the program needs: --strip-dwarf, the DWARF sections dropped.
// -Os is an optimization and left out - the program runs the same, larger
// and slower than with -Os. Any other call (Asyncify, which a Python
// program without --wasm-eh needs, an ST debug build) is refused: only
// Binaryen does that.
//
//   wasmOpt(argv, fs) -> { code, stdout, stderr }   argv without "wasm-opt"

/** The options wasm_eh_pass gives, besides the input and -o output. */
const KNOWN = new Set(["--strip-dwarf", "-Os", "-g"]);

/**
 * @param {string[]} argv
 * @param {{ files: Map<string, Uint8Array> }} fs
 */
export function wasmOpt(argv, fs) {
  const refuse = (why) => ({ code: 1, stdout: "", stderr: `wasm-opt (browser): ${why}\n` });
  let input, output;
  let strip = false;
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (a === "-o") output = argv[++i];
    else if (a === "--strip-dwarf") strip = true;
    else if (KNOWN.has(a) || a.startsWith("--enable-")) continue;
    else if (a.startsWith("-")) return refuse(`${a} needs Binaryen, which the browser does not have (a Python program builds here with --wasm-eh)`);
    else if (input) return refuse("one input");
    else input = a;
  }
  if (!input || !output) return refuse("an input and -o output");
  const key = (p) => p.replace(/^\/+/, "");
  const bytes = fs.files.get(key(input));
  if (!bytes) return refuse(`${input}: no such file`);
  const result = strip ? withoutDwarf(bytes) : bytes;
  if (!result) return refuse(`${input}: not a WebAssembly file`);
  fs.files.set(key(output), result);
  return { code: 0, stdout: "", stderr: "" };
}

/**
 * A WebAssembly file without its DWARF custom sections (.debug_*), or null
 * for one that is not.
 * @param {Uint8Array} b
 */
export function withoutDwarf(b) {
  if (b.length < 8 || b[0] !== 0 || b[1] !== 0x61 || b[2] !== 0x73 || b[3] !== 0x6d) return null;
  const parts = [b.subarray(0, 8)];
  let at = 8;
  const leb = () => {
    let v = 0;
    let shift = 0;
    let byte;
    do {
      byte = b[at++];
      v += (byte & 0x7f) * 2 ** shift;
      shift += 7;
    } while (byte & 0x80);
    return v;
  };
  const dec = new TextDecoder();
  while (at < b.length) {
    const start = at;
    const id = b[at++];
    const size = leb();
    const body = at;
    const end = body + size;
    if (end > b.length) return null;
    let keep = true;
    if (id === 0) {
      const n = leb();
      keep = !dec.decode(b.subarray(at, at + n)).startsWith(".debug");
    }
    if (keep) parts.push(b.subarray(start, end));
    at = end;
  }
  const out = new Uint8Array(parts.reduce((n, p) => n + p.length, 0));
  let o = 0;
  for (const p of parts) {
    out.set(p, o);
    o += p.length;
  }
  return out;
}
