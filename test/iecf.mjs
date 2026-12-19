// iecf's checker as a browser gets it: node test/iecf.mjs dist/iecf-<hash>.wasm
import { readFile } from "node:fs/promises";
import assert from "node:assert/strict";
import { load } from "../js/src/iecf.js";

const iecf = await load(readFile(process.argv[2]));
// The version and the commit: `0.0.1+3f2a9c1d0b7e`, the binary's own.
assert.match(iecf.version, /^\d+\.\d+\.\d+\+([0-9a-f]{12}(\.dirty\.[0-9a-f]{16})?|unknown)$/);

const main = { name: "main.st", text: "PROGRAM main\nVAR x : INT; END_VAR\nx := g; (* ünïcode *)\nEND_PROGRAM\n" };
const gvl = { name: "gvl.st", text: "VAR_GLOBAL g : INT; END_VAR\n" };

const strict = iecf.check([main, gvl]);
assert.equal(strict.length, 1);
assert.deepEqual(
  { code: strict[0].code, file: strict[0].file, line: strict[0].line, column: strict[0].column },
  { code: "E0010", file: "main.st", line: 3, column: 6 },
);
assert.deepEqual(iecf.check([main, gvl], { extensions: ["implicit-externals"] }), []);
assert.throws(() => iecf.check([], { extensions: ["nope"] }), /no extension 'nope'/);

// A check refused part-way leaves nothing for the next: its files are not
// the next check's, nor its extensions.
const stray = { name: "stray.st", text: "PROGRAM stray\nVAR y : INT; END_VAR\ny := nowhere;\nEND_PROGRAM\n" };
assert.throws(() => iecf.check([stray], { extensions: ["implicit-externals", "nope"] }), /no extension 'nope'/);
assert.deepEqual(iecf.check([gvl]), []);
assert.equal(iecf.check([main, gvl]).length, 1);

// Text nested without limit is an error, not the end of the module.
const deep = { name: "deep.st", text: main.text.replace("x := g;", `x := ${"(".repeat(100000)}g${")".repeat(100000)};`) };
assert.match(iecf.check([deep, gvl])[0].message, /nested too deeply/);
assert.equal(iecf.check([{ name: "base.st", text: main.text.replace("x := g;", "x := 1#0;") }, gvl])[0].code, "E0004");
assert.equal(iecf.check([main, gvl]).length, 1);

// A large file, to grow the module's memory between calls.
const big = { name: "big.st", text: main.text.replace("x := g;", "x := g;\n".repeat(20000)) };
assert.equal(iecf.check([big, gvl]).length, 20000);
assert.deepEqual(iecf.check([main, gvl], { extensions: ["implicit-externals"] }), []);

console.log(`iecf ${iecf.version}: the wasm module checks as the command line does`);
