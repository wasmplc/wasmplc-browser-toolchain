//! test_iecf_debug.py, ported with its names: ST breakpoints and
//! stepping, in a debug build iecf made (spec/debugging.md §2c,
//! wasmplc-toolchain/wasmplc-build/IECF.md).
//!
//! On the real scan engine, in the maintenance posture a debug build
//! needs: the stop is the one the Python tasks' debugger has (a stop by
//! replay inside the tick, wasmplc-toolchain/wasmplc-build/PYTHON.md §10a), driven by the same
//! `dbg` op, so what is under test is that ST reaches it - a breakpoint by the user's file and line,
//! a step into, over and out of a function block, the variables as the
//! program left them, and no tick lost or run twice across a stop.

#[path = "support/scan_run.rs"]
mod scan_run;
mod support;

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Output;

use scan_run::*;
use serde_json::{json, Value};
use support::{installed_compiler, run_build, said, Compiler};

const COUNTER: &str = "FUNCTION_BLOCK Counter
VAR_INPUT amount : INT; END_VAR
VAR_OUTPUT total : INT; END_VAR
total := total + amount;
total := total + 0;
END_FUNCTION_BLOCK
";

const MAIN: &str = "PROGRAM main
VAR
    c : Counter;
    n : INT;
END_VAR
VAR
    out AT %QW0 : INT;
END_VAR
n := n + 1;
c(amount := 2);
out := c.total;
END_PROGRAM

CONFIGURATION Config0
    RESOURCE Res0 ON PLC
        TASK task0(INTERVAL := T#10ms, PRIORITY := 0);
        PROGRAM instance0 WITH task0 : main;
    END_RESOURCE
END_CONFIGURATION
";

const P: &str = "RES0.INSTANCE0.";

/// iecf as this machine has it, or None after saying why the test skips
/// (the `iecf_bin` fixture).
fn iecf() -> Option<Compiler> {
    match installed_compiler("iecf") {
        Ok(compiler) => Some(compiler),
        Err(why) => {
            eprintln!("skipped: {why}");
            None
        }
    }
}

/// `source` built to `out` with `compiler`'s flags and `extra`, asserting
/// it built (`_build` with check=True).
fn build_checked(compiler: &Compiler, source: &Path, out: &Path, extra: &[OsString]) -> Output {
    let mut args: Vec<OsString> = vec!["st".into(), source.into(), "-o".into(), out.into()];
    args.extend(compiler.flags.iter().map(OsString::from));
    args.extend(extra.iter().cloned());
    let output = run_build(args, &[]);
    assert!(output.status.success(), "{}", said(&output));
    output
}

/// Counter and main in one file: main's `n := n + 1;` is line 16.
fn one_file(dir: &Path, compiler: &Compiler, extra: &[&str]) -> PathBuf {
    let src = dir.join("plant.st");
    std::fs::write(&src, format!("{COUNTER}\n{MAIN}")).unwrap();
    let out = dir.join("plant.wasm");
    let extra: Vec<OsString> = extra.iter().map(OsString::from).collect();
    build_checked(compiler, &src, &out, &extra);
    out
}

/// `wasm` loaded in the maintenance posture and started cold, holding the
/// I/O at a stop.
fn debugging(
    engine: &ScanEngine,
    wasm: &Path,
) -> (Client, std::collections::BTreeMap<String, Value>) {
    let mut c = engine.client();
    let r = c.call(
        "load",
        json!({"slot": "A", "path": wasm, "allow_debug": true}),
    );
    assert!(ok(&r), "{r}");
    let by_path = symbols_by_path(&mut c, "A");
    call_ok(
        &mut c,
        "activate",
        json!({"slot": "A", "mode": "cold", "pause_policy": "hold"}),
    );
    (c, by_path)
}

/// An INT where its symbol says.
fn int(c: &mut Client, symbol: &Value) -> i16 {
    let s = snap(c);
    i16_at(region_of(&s, symbol), symbol)
}

fn at(file: &str, line: u64, depth: u64) -> Value {
    json!({"file": file, "line": line, "depth": depth})
}

#[test]
fn test_a_breakpoint_stops_and_steps_go_into_over_and_out() {
    let Some(compiler) = iecf() else { return };
    let engine = start_engine();
    let tmp = tempfile::tempdir().unwrap();
    let wasm = one_file(tmp.path(), &compiler, &["--debug"]);
    let section = debug_section_head(&std::fs::read(&wasm).unwrap());
    assert_eq!(
        section,
        json!({"kind": "st-debug", "v": 0, "files": ["plant.st"]})
    );
    let (mut c, by_path) = debugging(&engine, &wasm);
    let n = by_path[&format!("{P}N")].clone();
    let total = by_path[&format!("{P}C.TOTAL")].clone();

    // A file the build does not have is said, and a line is the file's.
    let r = c.call(
        "dbg",
        json!({"breakpoints": [{"file": "nope.st", "line": 1}]}),
    );
    assert!(!ok(&r) && r["error"]["code"] == json!("NOT_FOUND"), "{r}");
    call_ok(
        &mut c,
        "dbg",
        json!({"breakpoints": [{"file": "plant.st", "line": 16}]}),
    );
    call_ok(&mut c, "run", Value::Null);

    // Before the statement runs: n is still what the start made it.
    assert_eq!(paused_at(&mut c), at("plant.st", 16, 0));
    assert_eq!(int(&mut c, &n), 0);

    // A step runs it, and the next statement's variables show it.
    assert_eq!(step(&mut c, "line"), at("plant.st", 17, 0));
    assert_eq!(int(&mut c, &n), 1);
    // A step at a call goes into the block: one deeper, at its first line.
    assert_eq!(step(&mut c, "line"), at("plant.st", 4, 1));
    assert_eq!(int(&mut c, &total), 0);
    assert_eq!(step(&mut c, "line"), at("plant.st", 5, 1));
    assert_eq!(int(&mut c, &total), 2);
    // Out of it: the caller's next statement.
    assert_eq!(step(&mut c, "out"), at("plant.st", 18, 0));

    // Past the tick's end a step stops at the next tick's first statement
    // - the breakpoint's line here - and over a call does not go in.
    call_ok(&mut c, "dbg", json!({"breakpoints": []}));
    assert_eq!(step(&mut c, "over"), at("plant.st", 16, 0));
    assert_eq!(
        int(&mut c, &n),
        1,
        "the tick the stop was in ran twice, or the next one early"
    );
    assert_eq!(step(&mut c, "over"), at("plant.st", 17, 0));
    assert_eq!(step(&mut c, "over"), at("plant.st", 18, 0));
    assert_eq!(int(&mut c, &total), 4);

    // On: back to RUN, and every tick since ran whole and once - the
    // program's own arithmetic says so.
    call_ok(&mut c, "dbg", json!({"resume": true}));
    run_on_after_resume(&mut c);
    call_ok(&mut c, "stop", Value::Null);
    let ticks = int(&mut c, &n);
    assert!(ticks > 5, "{ticks}");
    let out = by_path[&format!("{P}OUT")].clone();
    assert!(int(&mut c, &total) == 2 * ticks && int(&mut c, &out) == 2 * ticks);
}

/// The build service joins a project's files into one text; with the map
/// of that join a breakpoint is (the user's file, its own line), and a
/// file with no statement is not one of the debugger's.
#[test]
fn test_a_breakpoint_is_in_the_users_file_of_a_joined_project() {
    let Some(compiler) = iecf() else { return };
    let engine = start_engine();
    let tmp = tempfile::tempdir().unwrap();
    let types = "TYPE Level : (LOW, HIGH); END_TYPE\n";
    let joined = [types, COUNTER, MAIN].join("\n\n");
    let src = tmp.path().join("project.st");
    std::fs::write(&src, joined).unwrap();
    let mut rows = Vec::new();
    let mut line = 1;
    for (name, text) in [
        ("types.st", types),
        ("counter.st", COUNTER),
        ("main.st", MAIN),
    ] {
        let count = text.matches('\n').count() + 1;
        rows.push(json!([name, line, count]));
        line += count + 1; // the "\n\n" between two files
    }
    let map = tmp.path().join("map.json");
    std::fs::write(&map, Value::Array(rows).to_string()).unwrap();
    let out = tmp.path().join("project.wasm");
    build_checked(
        &compiler,
        &src,
        &out,
        &["--debug".into(), "--source-map".into(), map.into()],
    );
    assert!(contains_bytes(
        &std::fs::read(&out).unwrap(),
        br#""files": ["counter.st", "main.st"]"#
    ));

    let (mut c, _) = debugging(&engine, &out);
    call_ok(
        &mut c,
        "dbg",
        json!({"breakpoints": [{"file": "main.st", "line": 10}]}),
    );
    call_ok(&mut c, "run", Value::Null);
    assert_eq!(paused_at(&mut c), at("main.st", 10, 0));
    assert_eq!(step(&mut c, "line"), at("counter.st", 4, 1));
    let r = c.call("stop", Value::Null);
    assert!(ok(&r), "a stop from a suspension drains it: {r}");
    assert_eq!(c.call("status", Value::Null)["state"], json!("STOP"));
}

#[test]
fn test_a_debug_build_is_refused_in_production_and_a_plain_one_has_no_debugger() {
    let Some(compiler) = iecf() else { return };
    let engine = start_engine();
    let tmp = tempfile::tempdir().unwrap();
    let debug = one_file(tmp.path(), &compiler, &["--debug"]);
    let r = engine
        .client()
        .call("load", json!({"slot": "A", "path": debug}));
    assert!(!ok(&r) && r["error"]["code"] == json!("DEBUG_BUILD"), "{r}");

    let plain = one_file(tmp.path(), &compiler, &[]);
    let blob = std::fs::read(&plain).unwrap();
    assert!(
        !contains_bytes(&blob, b"wasmplc.debug") && !contains_bytes(&blob, b"wasmplc_dbg_resume")
    );
    // No drive (wasmplc_drive) and no debugger in it.
    assert!(!contains_bytes(&blob, b"wasmplc_drive"));
}

/// `profile` runs each task by itself to time it, outside the tick: a
/// breakpoint does not stop there, where nothing could resume it.
#[test]
fn test_a_profile_runs_through_a_breakpoint() {
    let Some(compiler) = iecf() else { return };
    let engine = start_engine();
    let tmp = tempfile::tempdir().unwrap();
    let (mut c, _) = debugging(&engine, &one_file(tmp.path(), &compiler, &["--debug"]));
    call_ok(
        &mut c,
        "dbg",
        json!({"breakpoints": [{"file": "plant.st", "line": 16}]}),
    );
    let r = call_ok(&mut c, "profile", json!({"cycles": 3}));
    assert_eq!(r["tasks"][0]["calls"], json!(3));
    assert_ne!(c.call("status", Value::Null)["state"], json!("PAUSE"));
}

/// --debug with matiec and no Python task is the build it always was:
/// matiec has no hook before a statement.
#[test]
fn test_matiec_has_no_st_breakpoints() {
    let compiler = match installed_compiler("matiec") {
        Ok(compiler) => compiler,
        Err(why) => {
            eprintln!("skipped: {why}");
            return;
        }
    };
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("plant.st");
    std::fs::write(&src, format!("{COUNTER}\n{MAIN}")).unwrap();
    let out = tmp.path().join("plant.wasm");
    build_checked(&compiler, &src, &out, &["--debug".into()]);
    assert!(!contains_bytes(
        &std::fs::read(&out).unwrap(),
        b"wasmplc.debug"
    ));
}
