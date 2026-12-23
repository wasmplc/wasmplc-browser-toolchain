// Generates what cc.cpp builds in, from the pinned zig: for each way
// wasmplc-build calls `zig cc` (PROFILES), and C++ as `zig c++`, the command
// zig itself runs for it (`zig cc -###`) - clang's cc1 for a compile, wasm-ld for a link - with
// slots where each call's own files and options go:
//
//   cc.inc   the profiles: their `zig cc` options (the key a call is
//            matched by) and zig's command, paths moved under /zig;
//   rt/      the C runtime zig links a wasm32-wasi program with (its
//            libc.a, compiler-rt, crt1-reactor.o, ...), served at /zig/rt.
//
// A call's own options are what zig passes through: -isystem (after zig's
// own), -D and -I (in their order, after zig's -D NDEBUG), the input and the
// output (and its name, -main-file-name). Everything else is the profile, matched exactly: a call no profile
// has is refused, never guessed.
//
//   node gen-cc.mjs <zig> <out>
import { copyFileSync, existsSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { basename, dirname, join } from "node:path";
import { spawnSync } from "node:child_process";

const [zig, out] = process.argv.slice(2);
mkdirSync(out, { recursive: true });

// wasmplc-build's compile_wasm calls.
const FEATURES = "-mcpu=mvp+bulk_memory+sign_ext+mutable_globals+nontrapping_fptoint+multivalue";
// The heap's bounds, exported since 2026-12-21 (compile.rs's
// HEAP_BOUNDS_EXPORTS): where WAMR ends the memory it shrinks.
const HEAP_BOUNDS = ["-Wl,--export=__heap_base", "-Wl,--export=__data_end"];
// setjmp/longjmp as wasm exceptions, in either form.
const EH = ["-mexception-handling", "-mllvm", "-wasm-enable-sjlj"];
const PROFILES = [
  // a program without Python: wasm32-freestanding, no libc
  ["--target=wasm32-freestanding", "-O2", FEATURES, "-c"],
  ["--target=wasm32-freestanding", FEATURES, "-nostdlib", "-Wl,--no-entry", "-Wl,--strip-all", "-Wl,-z,stack-size=32768"],
  // a debug build whose ST statements stop: a breakpoint leaves the program
  // by setjmp/longjmp, in either form of wasm exceptions
  ["--target=wasm32-freestanding", "-O2", FEATURES, "-c", ...EH, "-mllvm", "-wasm-use-legacy-eh=false"],
  ["--target=wasm32-freestanding", "-O2", FEATURES, "-c", ...EH],
  // a debug build: the names kept, for the debugger
  ["--target=wasm32-freestanding", FEATURES, "-nostdlib", "-Wl,--no-entry", "-Wl,-z,stack-size=32768"],
  // the same two as wasmplc-build links them since: an iecf program's 8 KB
  // stack (compilers.rs, stack_bytes) and the heap's bounds. The two above
  // stay: a C, C++ or Rust program is linked with them.
  ["--target=wasm32-freestanding", FEATURES, "-nostdlib", "-Wl,--no-entry", "-Wl,--strip-all", "-Wl,-z,stack-size=8192", ...HEAP_BOUNDS],
  ["--target=wasm32-freestanding", FEATURES, "-nostdlib", "-Wl,--no-entry", "-Wl,-z,stack-size=8192", ...HEAP_BOUNDS],
  // with Python tasks: wasm32-wasi, wasi-libc, setjmp/longjmp (how Python's
  // VM raises) as wasm exceptions (wasm_eh.rs's ExceptionForm::cflags and
  // EH_WASM_STACK). In Wasm 3.0's form (try_table, exnref), the default
  // since 2026-12-22, and in the legacy form (try, delegate), which a
  // project still chooses with `"exceptions": "legacy"` or --exceptions.
  ["--target=wasm32-wasi", "-Os", "-g", ...EH, "-mllvm", "-wasm-use-legacy-eh=false", "-c"],
  ["--target=wasm32-wasi", "-Os", "-g", ...EH, "-c"],
  ["--target=wasm32-wasi", "-lc", "-mexec-model=reactor", "-Wl,--no-entry", "-Wl,--export-dynamic", "-Wl,-z,stack-size=32768"],
  ["--target=wasm32-wasi", "-lc", "-mexec-model=reactor", "-Wl,--no-entry", "-Wl,--export-dynamic", "-Wl,-z,stack-size=32768", ...HEAP_BOUNDS],
  // C++, as `zig c++` compiles it (a profile that starts with "c++"): for
  // wasm32-wasi, where libc++'s headers are, no exceptions or RTTI; the
  // object links as freestanding code (the link profile above) while it
  // calls no C library
  ["c++", "--target=wasm32-wasi", "-O2", FEATURES, "-fno-exceptions", "-fno-rtti", "-c"],
];

const lib = join(dirname(zig), "lib");
const work = join(out, "work");
rmSync(work, { recursive: true, force: true });
mkdirSync(work);
writeFileSync(join(work, "in.c"), "int f(void) { return 0; }\n");
writeFileSync(join(work, "in.cpp"), "int f() { return 0; }\n");
writeFileSync(join(work, "obj.o"), "");
mkdirSync(join(out, "rt"), { recursive: true });

// The command zig prints for `args` (-### writes it to stderr), as argv:
// `zig c++` for args that start with "c++", else `zig cc`.
function zigCommand(args, tool) {
  const driver = args[0] === "c++" ? ["c++", ...args.slice(1)] : ["cc", ...args];
  const said = spawnSync(zig, [...driver, "-###"], { cwd: work, encoding: "utf8" }).stderr + "";
  const line = said.split("\n").find((l) => (tool === "cc1" ? l.includes('"-cc1"') : l.startsWith("wasm-ld ")));
  if (!line) throw new Error(`zig cc ${args.join(" ")} -### printed no ${tool} command:\n${said}`);
  return tool === "cc1"
    ? [...line.matchAll(/"((?:[^"\\]|\\.)*)"/g)].map((m) => m[1].replace(/\\(.)/g, "$1"))
    : line.split(" ");
}

const rt = new Map();
const profiles = PROFILES.map((profile) => {
  const link = !profile.includes("-c");
  let cmd;
  if (link) {
    cmd = zigCommand([...profile, "-o", "out.wasm", "obj.o"], "wasm-ld").map((a) => {
      if (a === "obj.o") return "@OBJS@";
      if (a === "out.wasm") return "@OUT@";
      // a runtime file in zig's cache: built in, at /zig/rt
      if (a.startsWith("/") && existsSync(a) && !a.startsWith(work)) {
        const name = basename(a);
        if (rt.has(name) && rt.get(name) !== a) throw new Error(`two runtime files named ${name}`);
        rt.set(name, a);
        return `/zig/rt/${name}`;
      }
      return a;
    });
  } else {
    const input = profile[0] === "c++" ? "in.cpp" : "in.c";
    const argv = zigCommand([...profile, "-isystem", "/@SYS@", "-D@DI@", input, "-o", "out.o"], "cc1");
    cmd = [];
    for (let i = argv.indexOf("-cc1") + 1; i < argv.length; i++) {
      const a = argv[i];
      if (a === "-isystem" && argv[i + 1] === "/@SYS@") { cmd.push("@SYS@"); i++; continue; }
      if (a === "-D" && argv[i + 1] === "@DI@") { cmd.push("@DI@"); i++; continue; }
      if (a === input) cmd.push(argv[i - 1] === "-main-file-name" ? "@MAIN@" : "@IN@");
      else if (a === "out.o") cmd.push("@OUT@");
      else if (a.endsWith("=" + work)) cmd.push(a.slice(0, -work.length) + "@CWD@");
      else if (a.startsWith(lib + "/")) cmd.push("/zig/lib/" + a.slice(lib.length + 1));
      else if (a.startsWith(dirname(dirname(zig)) + "/")) cmd.push("/zig/" + a.slice(dirname(dirname(zig)).length + 1));
      else cmd.push(a);
    }
    for (const slot of ["@SYS@", "@DI@", "@IN@", "@OUT@"])
      if (!cmd.includes(slot)) throw new Error(`no ${slot} in zig's cc1 for ${profile.join(" ")}`);
  }
  if (cmd.some((a) => a.includes(work) || a.includes(lib))) throw new Error(`a path of this machine is left in ${cmd.join(" ")}`);
  return { key: profile.join(" "), link, cmd };
});

for (const [name, path] of rt) copyFileSync(path, join(out, "rt", name));
rmSync(work, { recursive: true });

const c = (s) => JSON.stringify(s);
writeFileSync(
  join(out, "cc.inc"),
  "// generated by gen-cc.mjs from `zig cc -###`\n" +
    profiles.map((p, i) => `static const char *const cmd${i}[] = {\n${p.cmd.map((a) => "  " + c(a) + ",").join("\n")}\n};`).join("\n") +
    "\nconst Profile profiles[] = {\n" +
    profiles.map((p, i) => `  {${c(p.key)}, ${p.link}, cmd${i}, ${p.cmd.length}},`).join("\n") +
    "\n};\n",
);
console.log(`cc: ${profiles.length} profiles, runtime ${[...rt.keys()].join(" ")}`);
