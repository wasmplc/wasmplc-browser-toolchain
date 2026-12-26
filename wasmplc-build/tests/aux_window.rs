//! test_aux_window.py, ported with its names: the aux window
//! (wasmplc-core/spec/abi.md §5a, aux_window) - a module keeps the whole
//! aux region current between scans until the host names a window, then
//! only that window (none for an empty one), and brings a new window up
//! to date at once. Both compilers' glues, run straight in Node's
//! WebAssembly: a built module imports nothing, and the window is the
//! module's alone.
//!
//! Each test is of one compiler and skips, saying so, without it. Node
//! missing is a failure that says what to install (the Python skipped).

#[path = "support/scan_run.rs"]
mod scan_run;
mod support;

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

use scan_run::node;
use serde_json::{json, Value};
use support::{installed_compiler, run_build, said, section_json, Compiler};

// Two counters, and - for iecf - 300 block instances, each a DINT, a TIME
// and a BOOL: more values than the glue's copy plan holds (256 ops), so
// the window is tried on runs, on time conversions and on the values
// copied one at a time past the plan.
const PROGRAM: &str = "FUNCTION_BLOCK Cnt
VAR_INPUT k : DINT; END_VAR
VAR_OUTPUT v : DINT; t : TIME; b : BOOL; END_VAR
v := v + k;
t := t + T#1ms;
b := NOT b;
END_FUNCTION_BLOCK
PROGRAM main
VAR n : DINT; m : DINT; i : INT; c : ARRAY[1..300] OF Cnt; END_VAR
n := n + 1;
m := m + 2;
FOR i := 1 TO 300 DO c[i](k := i); END_FOR;
END_PROGRAM
CONFIGURATION cfg
  RESOURCE res ON PLC
    TASK t(INTERVAL := T#10ms, PRIORITY := 1);
    PROGRAM p WITH t : main;
  END_RESOURCE
END_CONFIGURATION
";

// matiec takes no array of block instances: its program, the counters.
const COUNTERS: &str = "PROGRAM main
VAR n : DINT; m : DINT; END_VAR
n := n + 1;
m := m + 2;
END_PROGRAM
CONFIGURATION cfg
  RESOURCE res ON PLC
    TASK t(INTERVAL := T#10ms, PRIORITY := 1);
    PROGRAM p WITH t : main;
  END_RESOURCE
END_CONFIGURATION
";

// A Node script: the module instantiated, the steps run, each step's aux
// region out as hex. Steps: ["init"], ["scan", n] (n scans of one tick),
// ["window", off, size], ["read"].
const RUNNER: &str = r#"
const fs = require("fs");
const [wasm, steps] = [process.argv.at(-2), JSON.parse(process.argv.at(-1))];
WebAssembly.instantiate(fs.readFileSync(wasm), {}).then(({ instance }) => {
  const x = instance.exports;
  const aux = () => Buffer.from(new Uint8Array(x.memory.buffer, x.aux_offset(), x.aux_size())).toString("hex");
  const out = [];
  for (const [op, a, b] of steps) {
    if (op === "init") x.init();
    else if (op === "scan") for (let i = 0; i < a; i++) x.scan(10000);
    else if (op === "window") out.push(x.aux_window(a, b));
    else if (op === "read") out.push(aux());
  }
  console.log(JSON.stringify(out));
});
"#;

/// The aux symbols of a module, by path.
type AuxSymbols = BTreeMap<String, Value>;

fn installed_or_skip(name: &'static str) -> Option<Compiler> {
    match installed_compiler(name) {
        Ok(compiler) => Some(compiler),
        Err(why) => {
            eprintln!("skipped: {why}");
            None
        }
    }
}

fn build(dir: &Path, compiler: &Compiler, text: &str) -> (PathBuf, AuxSymbols) {
    let src = dir.join("w.st");
    std::fs::write(&src, text).unwrap();
    let out = dir.join(format!("w_{}.wasm", compiler.name));
    let mut args: Vec<OsString> = vec!["st".into(), src.into(), "-o".into(), out.clone().into()];
    args.extend(compiler.flags.iter().map(OsString::from));
    let r = run_build(args, &[]);
    assert!(r.status.success(), "{}", said(&r));
    let symbols = section_json(&std::fs::read(&out).unwrap(), "wasmplc.symbols");
    let rows = match symbols.get("symbols") {
        Some(rows) if symbols.is_object() => rows.clone(),
        _ => symbols,
    };
    let aux = rows
        .as_array()
        .expect("the symbols are a list")
        .iter()
        .filter(|s| {
            s["flags"]
                .as_array()
                .is_some_and(|f| f.contains(&json!("aux")))
        })
        .map(|s| (s["path"].as_str().unwrap().to_owned(), s.clone()))
        .collect();
    (out, aux)
}

/// The steps run on the module in Node: each `window`'s answer and each
/// `read`'s hex.
fn run(wasm: &Path, steps: Value) -> Vec<Value> {
    let r = Command::new(node())
        .arg("-e")
        .arg(RUNNER)
        .arg(wasm)
        .arg(steps.to_string())
        .output()
        .expect("node runs");
    assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
    serde_json::from_slice::<Vec<Value>>(&r.stdout).expect("the runner's answer is a JSON list")
}

fn region(hex: &Value) -> Vec<u8> {
    let text = hex.as_str().expect("a read is hex");
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).expect("hex"))
        .collect()
}

fn at(symbol: &Value) -> usize {
    symbol["offset"].as_u64().unwrap() as usize
}

fn dint(hex: &Value, symbol: &Value) -> i32 {
    let bytes = region(hex);
    i32::from_le_bytes(bytes[at(symbol)..at(symbol) + 4].try_into().unwrap())
}

fn ns(hex: &Value, symbol: &Value) -> i64 {
    let bytes = region(hex);
    i64::from_le_bytes(bytes[at(symbol)..at(symbol) + 8].try_into().unwrap())
}

fn find<'a>(symbols: &'a AuxSymbols, suffix: &str) -> &'a Value {
    let hits: Vec<&Value> = symbols
        .iter()
        .filter(|(path, _)| path.to_uppercase().ends_with(&suffix.to_uppercase()))
        .map(|(_, s)| s)
        .collect();
    assert_eq!(
        hits.len(),
        1,
        "{suffix}: {:?}",
        symbols.keys().take(20).collect::<Vec<_>>()
    );
    hits[0]
}

fn check_counters(wasm: &Path, symbols: &AuxSymbols) {
    let (n, m) = (find(symbols, ".N"), find(symbols, ".M"));
    let got = run(
        wasm,
        json!([
            ["init"],
            ["scan", 5],
            ["read"], // 0: no window yet: the whole region
            ["window", at(n), 0],
            ["scan", 3],
            ["read"], // 2: an empty window: nothing kept
            ["window", at(m), 4],
            ["read"], // 4: m's window, up to date at once
            ["scan", 2],
            ["read"], // 5: m kept, n not
            ["window", 0, 1u64 << 30],
            ["read"], // 7: the whole region again, at once
        ]),
    );
    assert_eq!((dint(&got[0], n), dint(&got[0], m)), (5, 10));
    assert!(got[1] == json!(1) && dint(&got[2], n) == 5); // n ran on to 8; its copy did not
    assert!(got[3] == json!(1) && dint(&got[4], m) == 16 && dint(&got[4], n) == 5);
    assert!(dint(&got[5], m) == 20 && dint(&got[5], n) == 5);
    assert!(got[6] == json!(1) && (dint(&got[7], n), dint(&got[7], m)) == (10, 20));
}

#[test]
fn test_iecf_keeps_only_the_hosts_window_of_the_aux_region() {
    let Some(compiler) = installed_or_skip("iecf") else {
        return;
    };
    let tmp = tempfile::tempdir().unwrap();
    let (wasm, symbols) = build(tmp.path(), &compiler, PROGRAM);
    check_counters(&wasm, &symbols);
    // Past the copy plan: an instance's TIME (a conversion) and its DINT,
    // late in the region, in a window of their own.
    let (t, v) = (find(&symbols, ".C[299].T"), find(&symbols, ".C[299].V"));
    let lo = at(t).min(at(v));
    let hi = (at(t) + 8).max(at(v) + 4);
    let first = find(&symbols, ".C[1].V");
    let got = run(
        &wasm,
        json!([
            ["init"],
            ["scan", 1],
            ["window", lo, hi - lo],
            ["scan", 6],
            ["read"]
        ]),
    );
    assert!(ns(&got[1], t) == 7_000_000 && dint(&got[1], v) == 7 * 299);
    assert_eq!(dint(&got[1], first), 1); // outside the window: as the first scan left it
}

#[test]
fn test_matiec_keeps_only_the_hosts_window_of_the_aux_region() {
    let Some(compiler) = installed_or_skip("matiec") else {
        return;
    };
    let tmp = tempfile::tempdir().unwrap();
    let (wasm, symbols) = build(tmp.path(), &compiler, COUNTERS);
    check_counters(&wasm, &symbols);
}
