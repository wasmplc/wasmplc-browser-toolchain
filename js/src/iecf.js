// Structured Text's checker: iecf's check (iecf/ in this repository)
// behind one call, in the browser or in Node.
//
//   import { load } from "@wasmplc/browser-toolchain/iecf";
//   const iecf = await load(fetch("iecf-<hash>.wasm"));   // or the bytes, or the compiled module
//   iecf.version;                                  // "0.0.1+3f2a9c1d0b7e", as `iecf --version`
//   iecf.check([{ name: "main.st", text }], { extensions: ["implicit-externals"] });
//   // -> [{ code, severity, message, file, start, end, line, column, end_line, end_column }]
//
// The diagnostics are those `iecf check --format json` prints for the
// same files. `start`/`end` are byte offsets in the UTF-8 text; `line`
// and `column` are 1-based, the column counting characters.

const encoder = new TextEncoder();
const decoder = new TextDecoder();

export async function load(source) {
  const resolved = await source;
  const { module, instance } =
    resolved instanceof WebAssembly.Module
      ? { module: resolved, instance: await WebAssembly.instantiate(resolved, {}) }
      : typeof Response !== "undefined" && resolved instanceof Response
        ? await WebAssembly.instantiateStreaming(resolved, {})
        : await WebAssembly.instantiate(resolved, {});
  let x = instance.exports;

  // A NEW INSTANCE OF THE SAME MODULE, after a check that did not end: one
  // refused part-way holds the files it was given, which the next check
  // would read as its own, and one that trapped (the module is built to
  // abort on a panic) answers nothing ever again. A browser may refuse to
  // make an instance of a large module on its main thread: then it is
  // made in the background, and a check asked for meanwhile says so.
  const restart = () => {
    try {
      x = new WebAssembly.Instance(module, {}).exports;
    } catch {
      x = null;
      WebAssembly.instantiate(module, {}).then((again) => {
        x = again.exports;
      });
    }
  };

  // Copies bytes into the module's input buffer. The module may grow its
  // memory in the call, so the view is taken after it.
  const put = (bytes) => {
    const at = x.iecf_buffer(bytes.length);
    new Uint8Array(x.memory.buffer, at, bytes.length).set(bytes);
  };
  const result = (len) => decoder.decode(new Uint8Array(x.memory.buffer, x.iecf_result(), len));

  return {
    version: result(x.iecf_version()),

    check(files, options) {
      if (x === null) throw new Error("iecf: starting again after a check that did not end");
      try {
        return check(files, options);
      } catch (e) {
        restart();
        if (e instanceof WebAssembly.RuntimeError)
          throw new Error(`iecf: the checker stopped on this text (${e.message})`, { cause: e });
        throw e;
      }
    },
  };

  function check(files, { extensions = [] } = {}) {
    {
      for (const { name, text } of files) {
        const n = encoder.encode(name);
        const t = encoder.encode(text);
        const both = new Uint8Array(n.length + t.length);
        both.set(n);
        both.set(t, n.length);
        put(both);
        if (x.iecf_add_file(n.length, t.length) !== 0) throw new Error(`iecf: ${name} is not UTF-8`);
      }
      for (const e of extensions) {
        const n = encoder.encode(e);
        put(n);
        if (x.iecf_extension(n.length) !== 0) throw new Error(`iecf: no extension '${e}'`);
      }
      return JSON.parse(result(x.iecf_check()));
    }
  }
}
