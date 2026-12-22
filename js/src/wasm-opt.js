// wasm-opt for the build in the browser: Binaryen itself, as binaryen.js
// (the npm package, at pins.json's version), given the calls wasmplc-build
// makes of the wasm-opt command. The same Binaryen with the same passes, so
// a program comes out byte for byte as the native build's
// (test/program.mjs).
//
// Until 2026-12-22 this only dropped the DWARF sections and left -Os out: a
// program with Python tasks was about 15% larger than the native build's,
// and the calls wasmplc-build has made since (--skip-pass, --metrics,
// --remove-exports) were refused.
//
//   wasmOpt(argv, fs, binaryen) -> { code, stdout, stderr }
//     argv without "wasm-opt"; binaryen: binaryen.js's default export
//
// An option it does not know is refused, never ignored: a program built
// with a pass left out would run, and be another program than the one the
// native build makes.

/** The command's --enable- options and binaryen.js's names for them. */
const FEATURES = {
  "bulk-memory": "BulkMemory",
  "nontrapping-float-to-int": "NontrappingFPToInt",
  "sign-ext": "SignExt",
  "exception-handling": "ExceptionHandling",
  // with exception-handling, Wasm 3.0's exceptions (exnref is a reference
  // type): wasmplc-build asks for both since 2026-12-22 (wasm_eh.rs's
  // ExceptionForm::wasm_opt_features)
  "reference-types": "ReferenceTypes",
};

/** The passes run as options of their own, in the order given. */
const PASSES = new Set(["strip-dwarf", "remove-exports"]);

/**
 * @param {string[]} argv
 * @param {{ files: Map<string, Uint8Array> }} fs
 * @param {any} [binaryen]
 */
export function wasmOpt(argv, fs, binaryen) {
  const refuse = (why) => ({ code: 1, stdout: "", stderr: `wasm-opt (browser): ${why}\n` });
  if (!binaryen) return refuse("a program with Python tasks, or a debug build, needs Binaryen: give build() its binaryen.js (tools.binaryen)");
  let input, output;
  let names = false;
  let optimize = false;
  let metrics = false;
  let features = 0;
  const passes = [];
  const skip = [];
  const given = [];
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (a === "-o") output = argv[++i];
    else if (a === "-g") names = true;
    else if (a === "-Os") {
      optimize = true;
      passes.push("-Os");
    } else if (a === "--metrics") metrics = true;
    else if (a.startsWith("--skip-pass=")) skip.push(a.slice("--skip-pass=".length));
    else if (a.startsWith("--pass-arg=")) {
      const [key, ...value] = a.slice("--pass-arg=".length).split("@");
      given.push([key, value.join("@")]);
    } else if (a.startsWith("--enable-")) {
      const feature = binaryen.Features[FEATURES[a.slice("--enable-".length)]];
      if (feature === undefined) return refuse(`${a}: not a feature this knows`);
      features |= feature;
    } else if (PASSES.has(a.slice(2)) && a.startsWith("--")) passes.push(a.slice(2));
    else if (a.startsWith("-")) return refuse(`${a}: not an option this knows`);
    else if (input) return refuse("one input");
    else input = a;
  }
  if (!input || !output) return refuse("an input and -o output");
  const key = (p) => p.replace(/^\/+/, "");
  const bytes = fs.files.get(key(input));
  if (!bytes) return refuse(`${input}: no such file`);

  // binaryen.js keeps its options for the whole library, not a module: each
  // call sets every one it uses.
  binaryen.setDebugInfo(names);
  binaryen.setOptimizeLevel(optimize ? 2 : 0);
  binaryen.setShrinkLevel(optimize ? 1 : 0);
  // What the command does when it optimizes, and the library only if asked.
  binaryen.setGenerateStackIR(optimize);
  binaryen.setOptimizeStackIR(optimize);
  binaryen.clearPassesToSkip();
  for (const pass of skip) binaryen.addPassToSkip(pass);
  for (const [k, v] of given) binaryen.setPassArgument(k, v);
  let module;
  try {
    module = binaryen.readBinary(bytes);
    // Beside the module's own: the command adds to what the file says it uses.
    module.setFeatures(module.getFeatures() | features);
    for (const pass of passes) {
      if (pass === "-Os") module.optimize();
      else module.runPasses([pass]);
    }
    // Of the command's counts, the one wasmplc-build reads: whether the
    // program grows its memory. The library prints them to the console,
    // where nobody here can read them.
    if (metrics) {
      const grows = module.emitText().match(/\(memory\.grow\b/g)?.length ?? 0;
      return { code: 0, stdout: grows ? ` MemoryGrow     : ${grows}\n` : "", stderr: "" };
    }
    fs.files.set(key(output), new Uint8Array(module.emitBinary()));
    return { code: 0, stdout: "", stderr: "" };
  } catch (e) {
    return refuse(`${input}: ${e?.message ?? e}`);
  } finally {
    module?.dispose();
    for (const [k] of given) binaryen.setPassArgument(k, null);
    binaryen.clearPassesToSkip();
  }
}
