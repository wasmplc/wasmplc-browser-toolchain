// Writes a checker's identity into it: a `checker.identity` custom section
// holding `{compiler, version, commit?}` as JSON, appended to the module.
//   node tools/identity.mjs checker.wasm identity.json out.wasm
import { readFileSync, writeFileSync } from "node:fs";

const [input, identityFile, output] = process.argv.slice(2);
const identity = JSON.parse(readFileSync(identityFile, "utf8"));
for (const key of Object.keys(identity)) {
  if (!["compiler", "version", "commit"].includes(key)) throw new Error(`identity: unknown field '${key}'`);
}
if (!identity.compiler || !identity.version) throw new Error("identity: compiler and version are required");
if (identity.commit === "" || identity.commit === "unknown") delete identity.commit;

const module = readFileSync(input);
if (WebAssembly.Module.customSections(new WebAssembly.Module(module), "checker.identity").length) {
  throw new Error(`${input} already has an identity`);
}
const leb = (n) => {
  const bytes = [];
  do {
    let b = n & 0x7f;
    n >>>= 7;
    if (n) b |= 0x80;
    bytes.push(b);
  } while (n);
  return Buffer.from(bytes);
};
const name = Buffer.from("checker.identity");
const payload = Buffer.from(JSON.stringify(identity));
const body = Buffer.concat([leb(name.length), name, payload]);
writeFileSync(output, Buffer.concat([module, Buffer.from([0]), leb(body.length), body]));
