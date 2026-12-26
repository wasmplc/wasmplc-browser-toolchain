// Every checker in dist/ against the compiler its build uses: the same
// identity, and the same verdict on the same text.
//   node test/run.mjs            (after ./build.sh)
//   IECF_BIN   the build's iecf (default ../iecf/target/release/iecf)
//   ZIG        the build's zig (default: as build.sh)
import { zigVersion as pinnedZig } from "../tools/zig-version.mjs";
import { readFileSync, existsSync } from "node:fs";
import { execFileSync, spawnSync } from "node:child_process";
import { mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import assert from "node:assert/strict";
import { identityOf, sameCompiler } from "../js/src/identity.js";
import { checkMicroPython } from "../js/src/micropython.js";
import { checkC } from "../js/src/c.js";
import { checkCpp } from "../js/src/cpp.js";

const root = new URL("..", import.meta.url).pathname;
const manifest = JSON.parse(readFileSync(join(root, "dist/manifest.json"), "utf8"));
const pins = JSON.parse(readFileSync(join(root, "pins.json"), "utf8"));
const modules = {};
for (const [name, entry] of Object.entries(manifest.checkers)) {
  modules[name] = new WebAssembly.Module(readFileSync(join(root, "dist", entry.file)));
  assert.deepEqual(identityOf(modules[name]), entry.identity, `${name}: the identity inside is the manifest's`);
}
let failures = 0;
const ok = (what) => console.log(`ok    ${what}`);
const fail = (what) => {
  failures++;
  console.log(`FAIL  ${what}`);
};

// The matching rule.
assert.ok(sameCompiler({ compiler: "zig", version: "0.17.1" }, { compiler: "zig", version: "0.17.1" }));
assert.ok(!sameCompiler({ compiler: "zig", version: "0.17.1" }, { compiler: "zig", version: "0.17.0" }));
assert.ok(!sameCompiler({ compiler: "zig", version: "0.17.1" }, { compiler: "iecf", version: "0.17.1" }));
assert.ok(sameCompiler({ compiler: "iecf", version: "0.0.1", commit: "b82f0f1a1eb6" }, { compiler: "iecf", version: "0.0.1" }));
assert.ok(sameCompiler({ compiler: "m", version: "1", commit: "06bcfd5b7" }, { compiler: "m", version: "1", commit: "06bcfd5b74c6" }));
assert.ok(!sameCompiler({ compiler: "m", version: "1", commit: "06bcfd5b7" }, { compiler: "m", version: "1", commit: "16bcfd5b7" }));
assert.ok(!sameCompiler(null, { compiler: "m", version: "1" }));
ok("matching: version always, commit when both have one, short matches full");

// --- Structured Text: the identity is `iecf --version`'s.
const iecfBin = process.env.IECF_BIN ?? join(root, "../iecf/target/release/iecf");
if (existsSync(iecfBin)) {
  const v = execFileSync(iecfBin, ["--version"], { encoding: "utf8" }).trim().split(" ").pop();
  const [version, commit] = v.split("+");
  sameCompiler(identityOf(modules.iecf), { compiler: "iecf", version, commit })
    ? ok(`iecf: identity matches the build's iecf ${v}`)
    : fail(`iecf: identity ${JSON.stringify(identityOf(modules.iecf))} vs the build's ${v}`);
} else {
  console.log(`skip  iecf: no ${iecfBin} to compare the identity with`);
}
const iecfTest = spawnSync(process.execPath, [join(root, "test/iecf.mjs"), join(root, "dist", manifest.checkers.iecf.file)], { encoding: "utf8" });
iecfTest.status === 0 ? ok("iecf: " + iecfTest.stdout.trim()) : fail("iecf: " + iecfTest.stderr);

// --- MicroPython: the build's mpy-cross, at the same commit, gives the
// same verdict and the same error on the same line.
const mpyCross = join(root, "target/checkers/micropython/native/mpy-cross");
const mpyVersion = execFileSync(mpyCross, ["--version"], { encoding: "utf8" }); // MicroPython v1.29.0-preview.673.g06bcfd5b74 on ...
const tag = /MicroPython v(\S+)/.exec(mpyVersion)[1];
const server = { compiler: "micropython", version: tag.replace(/\.g[0-9a-f]+(-dirty)?$/, ""), commit: /\.g([0-9a-f]+)/.exec(tag)?.[1] };
sameCompiler(identityOf(modules.micropython), server)
  ? ok(`micropython: identity matches the build's mpy-cross ${tag}`)
  : fail(`micropython: identity ${JSON.stringify(identityOf(modules.micropython))} vs ${JSON.stringify(server)}`);
assert.ok(server.commit && pins.micropython.revision.startsWith(server.commit), "mpy-cross is at the pinned commit");

const py = {
  "good.py": 'IO = {"start": "%IX0.0"}\n\ndef scan(io):\n    io.motor = io.start and not io.stop\n',
  "syntax.py": "def scan(io):\n    x = = 1\n",
  "colon.py": "def scan(io)\n    pass\n",
  "indent.py": "def scan(io):\n    x = 1\n        y = 2\n",
  "return.py": "x = 1\nreturn x\n",
  "break.py": "def scan():\n    break\n",
  "assign.py": "def scan():\n    1 = x\n",
  "nonlocal.py": "def scan():\n    nonlocal q\n",
  "dup.py": "def f(a, a):\n    pass\n",
  "fstring.py": 'def scan():\n    x = f"{1 +}"\n',
  "keyword.py": "def scan():\n    f(a=1, 2)\n",
  "unicode.py": 'name = "ünïcode"\ndef scan():\n    return name\n',
  "big.py": Array.from({ length: 1500 }, (_, i) => `def f${i}(a, b):\n    return a * ${i} + b\n`).join(""),
};
const dir = mkdtempSync(join(tmpdir(), "checkers-"));
for (const [name, text] of Object.entries(py)) {
  writeFileSync(join(dir, "main.py"), text);
  const native = spawnSync(mpyCross, ["-s", "main.py", "-o", join(dir, "main.mpy"), "main.py"], { cwd: dir, encoding: "utf8" });
  const nativeLast = native.status === 0 ? "ok" : native.stderr.trim().split("\n").slice(-2).join(" | ");
  const t = performance.now();
  const d = checkMicroPython(modules.micropython, text);
  const ms = performance.now() - t;
  const wasmLast = d.length === 0 ? "ok" : `File "${d[0].file}", line ${d[0].line} ... ${d[0].message}`;
  const nativeLine = /line (\d+)/.exec(nativeLast)?.[1];
  const same = d.length === 0 ? nativeLast === "ok" : nativeLast.endsWith(d[0].message) && Number(nativeLine) === d[0].line;
  same ? ok(`micropython: ${name.padEnd(12)} ${ms.toFixed(1).padStart(6)} ms  ${wasmLast}`) : fail(`micropython: ${name}: build says ${nativeLast}, checker says ${wasmLast}`);
}
// Native code is left out on purpose (micropython/build.sh): still an error.
for (const deco of ["native", "viper"]) {
  const d = checkMicroPython(modules.micropython, `@micropython.${deco}\ndef scan():\n    pass\n`);
  d.length === 1 && d[0].line === 1 ? ok(`micropython: @micropython.${deco} is an error (${d[0].message})`) : fail(`micropython: @micropython.${deco}`);
}

// --- C: Aro from the build's zig. Its headers are inside the checker.
const zig = process.env.ZIG ?? join(root, `../wasmplc-server/dist/zig-${pinnedZig()}-host/ziglang/zig`);
const zigVersion = execFileSync(zig, ["version"], { encoding: "utf8" }).trim();
sameCompiler(identityOf(modules.c), { compiler: "zig", version: zigVersion })
  ? ok(`c: identity matches the build's zig ${zigVersion}`)
  : fail(`c: identity ${JSON.stringify(identityOf(modules.c))} vs zig ${zigVersion}`);
const good = `#include <stdint.h>
#include <stdbool.h>
#include <stddef.h>
#include <limits.h>
#include <float.h>
#include "plc.h"
static uint32_t count;
void scan(uint32_t dt_us) { (void)dt_us; if (io.start && !io.stop) count++; io.motor = count < UINT32_MAX; }
`;
const header = "#include <stdbool.h>\nstruct io { bool start, stop, motor; };\nextern struct io io;\n";
const c = [
  ["good", { "main.c": good, "plc.h": header }, []],
  ["undeclared", { "main.c": "int scan(void) { return nope; }\n" }, [[1, "error", /undeclared identifier 'nope'/]]],
  ["missing ;", { "main.c": "int scan(void) { int x = 1 return x; }\n" }, [[1, "error", /expected ';'/]]],
  ["wrong type", { "main.c": "struct s { int a; };\nint scan(void) { struct s v; return v + 1; }\n" }, [[2, "error", /invalid operands/]]],
  ["no header", { "main.c": '#include "missing.h"\n' }, [[1, "error", /not found/]]],
  ["second line", { "main.c": good.replace("count++;", "count++\n") + "", "plc.h": header }, [[9, "error", /expected ';'/]]],
];
for (const [name, files, expect] of c) {
  const t = performance.now();
  const d = checkC(modules.c, files).filter((x) => x.severity === "error");
  const ms = performance.now() - t;
  const match = d.length >= expect.length && expect.every(([line, sev, re], i) => d[i].line === line && d[i].severity === sev && re.test(d[i].message));
  const shown = d.map((x) => `${x.file}:${x.line}:${x.column} ${x.message}`).join("; ") || "no errors";
  match && (expect.length > 0 || d.length === 0) ? ok(`c: ${name.padEnd(12)} ${ms.toFixed(1).padStart(6)} ms  ${shown}`) : fail(`c: ${name}: ${shown}`);
}
// The build's compiler agrees on the clean program.
writeFileSync(join(dir, "main.c"), good);
writeFileSync(join(dir, "plc.h"), header);
const built = spawnSync(zig, ["cc", "-target", "wasm32-freestanding", "-c", "main.c", "-o", "main.o"], { cwd: dir, encoding: "utf8" });
built.status === 0 ? ok("c: the build's zig cc accepts the program the checker accepts") : fail(`c: zig cc: ${built.stderr}`);

// --- C++: clang's front end at zig's LLVM release, with zig's options. The
// same clang on the same text: the errors must be the same, line, column
// and message, as `zig c++` gives them.
sameCompiler(identityOf(modules.cpp), { compiler: "zig", version: zigVersion })
  ? ok(`cpp: identity matches the build's zig ${zigVersion}`)
  : fail(`cpp: identity ${JSON.stringify(identityOf(modules.cpp))} vs zig ${zigVersion}`);
const goodCpp = `#include <array>
#include <cstdint>
#include <numeric>
#include <algorithm>
#include <span>
#include <cmath>
#include <optional>
#include <bit>
#include "plc.h"
template <typename T, std::size_t N> class Average {
  std::array<T, N> v{};
  std::size_t i = 0;
public:
  void add(T x) { v[i++ % N] = x; }
  T get() const { return std::accumulate(v.begin(), v.end(), T{}) / T(N); }
};
static Average<float, 8> level;
constexpr std::uint32_t mask = std::bit_ceil(5u);
std::optional<float> limit(std::span<const float> xs) {
  if (xs.empty()) return std::nullopt;
  return *std::max_element(xs.begin(), xs.end());
}
extern "C" void scan(std::uint32_t dt_us) {
  (void)dt_us;
  level.add(io.level);
  io.pump = std::fabs(level.get()) > 0.5f && !io.stop;
  io.count = mask;
}
`;
const headerCpp = "#include <cstdint>\nstruct Io { float level; bool stop, pump; std::uint32_t count; };\nextern Io io;\n";
const cpp = [
  ["good", { "main.cpp": goodCpp, "plc.h": headerCpp }, true],
  ["undeclared", { "main.cpp": "int scan() { return nope; }\n" }, false],
  ["missing ;", { "main.cpp": "int scan() { int x = 1 return x; }\n" }, false],
  ["template", { "main.cpp": "#include <array>\nstd::array<int, 2> a{1, 2};\nint f() { return a.at(\"x\"); }\n" }, false],
  ["throw", { "main.cpp": "void f() { throw 1; }\n" }, false],
  ["typeid", { "main.cpp": "#include <typeinfo>\nint x;\nauto& t = typeid(x);\n" }, false],
  ["constexpr", { "main.cpp": "constexpr int d(int x) { return 10 / x; }\nconstexpr int z = d(0);\n" }, false],
  ["overload", { "main.cpp": "struct A {};\nvoid g(int);\nvoid h() { g(A{}); }\n" }, false],
  ["second line", { "main.cpp": goodCpp.replace("level.add(io.level);", "level.add(io.level)"), "plc.h": headerCpp }, false],
];
const errorsOf = (stderr) => stderr.split("\n").map((l) => /^(.+?):(\d+):(\d+): (?:fatal error|error): (.*)$/.exec(l)).filter(Boolean).map((m) => `${m[1].split("/").pop()}:${m[2]}:${m[3]} ${m[4]}`);
for (const [name, files, clean] of cpp) {
  const t = performance.now();
  const d = checkCpp(modules.cpp, files).filter((x) => x.severity === "error");
  const ms = performance.now() - t;
  const mine = d.map((x) => `${x.file.split("/").pop()}:${x.line}:${x.column} ${x.message}`);
  for (const [n, text] of Object.entries(files)) writeFileSync(join(dir, n), text);
  const z = spawnSync(zig, ["c++", "-target", "wasm32-wasi", "-fno-exceptions", "-fno-rtti", "-std=c++20", "-c", "main.cpp", "-o", "main.o"], { cwd: dir, encoding: "utf8" });
  const theirs = errorsOf(z.stderr);
  const same = JSON.stringify(mine) === JSON.stringify(theirs) && (clean ? mine.length === 0 && z.status === 0 : mine.length > 0);
  same ? ok(`cpp: ${name.padEnd(12)} ${ms.toFixed(1).padStart(7)} ms  ${mine.join("; ") || "no errors"}`) : fail(`cpp: ${name}:\n      checker: ${mine.join("; ")}\n      zig c++: ${theirs.join("; ")}`);
}
// A standard header neither allowed nor pulled in by one: not found by the
// checker (zig has it; the checker leaves it out).
const ios = checkCpp(modules.cpp, { "main.cpp": "#include <iostream>\n" }).filter((x) => x.severity === "error");
ios.length === 1 && /'iostream' file not found/.test(ios[0].message) ? ok("cpp: <iostream>, outside the built-in headers, is not found") : fail(`cpp: <iostream>: ${JSON.stringify(ios)}`);

console.log(failures ? `\n${failures} failed` : "\nall checkers agree with their build compilers");
process.exit(failures ? 1 : 0);
