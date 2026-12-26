//! test_iecf_both_debug.py, ported with its names: ST and Python
//! statements stopping in one debug build (wasmplc-core/spec/abi.md §2b,
//! "One debugger in a module"; spec/debugging.md §2c).
//!
//! A project with an ST task and a Python task, built by iecf with
//! --debug, on the real scan engine: a breakpoint in each language is hit
//! in one tick, a step goes from the last ST statement into Python and
//! from the last Python line into the next tick's ST, and no tick is lost
//! or run twice in either language across the stops.
//!
//! Skips, saying so, without iecf or the Python externals (the
//! `iecf_bin` and `debug_env` fixtures).

#[path = "support/scan_run.rs"]
mod scan_run;
mod support;

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Output;

use scan_run::*;
use serde_json::{json, Value};
use support::{installed_compiler, run_build, said, Compiler};

// Line numbers are load-bearing: 7 is `n := n + 1;`, 8 `twice := n * 2;`.
const ST: &str = "PROGRAM main
VAR
    n : INT;
    twice : INT;
END_VAR

n := n + 1;
twice := n * 2;
END_PROGRAM
";

// 6 is `retain.runs = retain.runs + 1`, 7 `seen = retain.runs`.
const PY: &str = r#"RETAIN = {"runs": "DINT"}
seen = 0

def scan():
    global seen
    retain.runs = retain.runs + 1
    seen = retain.runs
"#;

const P: &str = "RES0.MAIN_INST.";

/// iecf and the debug environment, or None after saying why the test
/// skips.
fn iecf_and_debug_environment() -> Option<(Compiler, Vec<(String, String)>)> {
    let compiler = match installed_compiler("iecf") {
        Ok(compiler) => compiler,
        Err(why) => {
            eprintln!("skipped: {why}");
            return None;
        }
    };
    match debug_environment() {
        Ok(environment) => Some((compiler, environment)),
        Err(why) => {
            eprintln!("skipped: {why}");
            None
        }
    }
}

/// The project built (`_build` with check=True).
fn build(
    dir: &Path,
    compiler: &Compiler,
    environment: &[(String, String)],
    extra: &[&str],
) -> (PathBuf, Output) {
    std::fs::write(dir.join("project.st"), ST).unwrap();
    std::fs::write(dir.join("super.py"), PY).unwrap();
    std::fs::write(
        dir.join("wasmplc.json"),
        json!({"config": {
            "name": "Config0", "resource": "Res0",
            "tasks": [{"name": "fast", "interval_us": 10000, "priority": 0},
                      {"name": "slow", "interval_us": 10000, "priority": 1}],
            "instances": [{"name": "main_inst", "pou": "main", "task": "fast"},
                          {"name": "super_inst", "pou": "super", "task": "slow"}],
        }})
        .to_string(),
    )
    .unwrap();
    let out = dir.join("both.wasm");
    let mut args: Vec<OsString> = vec![
        "st".into(),
        dir.join("project.st").into(),
        "-o".into(),
        out.clone().into(),
    ];
    args.extend(compiler.flags.iter().map(OsString::from));
    args.extend([
        "--config".into(),
        dir.join("wasmplc.json").into(),
        "--py".into(),
        dir.join("super.py").into(),
    ]);
    args.extend(extra.iter().map(OsString::from));
    let output = run_build(args, environment);
    assert!(output.status.success(), "{}", said(&output));
    (out, output)
}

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

/// A DINT or an INT where its symbol says.
fn value(c: &mut Client, symbol: &Value) -> i32 {
    let s = snap(c);
    let region = region_of(&s, symbol);
    if symbol["type"] == json!("DINT") {
        i32_at(region, symbol)
    } else {
        i16_at(region, symbol) as i32
    }
}

fn at(file: &str, line: u64) -> Value {
    json!({"file": file, "line": line, "depth": 0})
}

#[test]
fn test_both_languages_stop_in_one_tick() {
    let Some((compiler, environment)) = iecf_and_debug_environment() else {
        return;
    };
    let engine = start_engine();
    let tmp = tempfile::tempdir().unwrap();
    let (wasm, _) = build(tmp.path(), &compiler, &environment, &["--debug"]);
    let section = debug_section_head(&std::fs::read(&wasm).unwrap());
    // Python's files first, then ST's.
    assert_eq!(
        section,
        json!({"kind": "st-py-debug", "v": 0, "files": ["super.py", "project.st"]})
    );
    let (mut c, by_path) = debugging(&engine, &wasm);
    let n = by_path[&format!("{P}N")].clone();
    let twice = by_path[&format!("{P}TWICE")].clone();
    let runs = by_path["RES0.SUPER_INST.RUNS"].clone();

    call_ok(
        &mut c,
        "dbg",
        json!({"breakpoints": [{"file": "project.st", "line": 7},
                               {"file": "super.py", "line": 6}]}),
    );
    call_ok(&mut c, "run", Value::Null);

    // Tick 0: ST's task first, stopped before its first statement.
    assert_eq!(paused_at(&mut c), at("project.st", 7));
    assert!(value(&mut c, &n) == 0 && value(&mut c, &runs) == 0);
    // On: the rest of the IEC task, then Python's, in the same tick.
    assert_eq!(resume(&mut c), at("super.py", 6));
    assert!(value(&mut c, &n) == 1 && value(&mut c, &twice) == 2);
    assert_eq!(value(&mut c, &runs), 0);
    // On: Python's task finishes the tick; the next one stops in ST again.
    assert_eq!(resume(&mut c), at("project.st", 7));
    assert_eq!(
        value(&mut c, &n),
        1,
        "the tick the stops were in ran twice, or the next one early"
    );
    assert_eq!(value(&mut c, &runs), 1);
}

#[test]
fn test_a_step_goes_from_one_language_into_the_other() {
    let Some((compiler, environment)) = iecf_and_debug_environment() else {
        return;
    };
    let engine = start_engine();
    let tmp = tempfile::tempdir().unwrap();
    let (wasm, _) = build(tmp.path(), &compiler, &environment, &["--debug"]);
    let (mut c, by_path) = debugging(&engine, &wasm);
    let n = by_path[&format!("{P}N")].clone();
    let twice = by_path[&format!("{P}TWICE")].clone();
    let runs = by_path["RES0.SUPER_INST.RUNS"].clone();

    call_ok(
        &mut c,
        "dbg",
        json!({"breakpoints": [{"file": "project.st", "line": 8}]}),
    );
    call_ok(&mut c, "run", Value::Null);
    assert_eq!(paused_at(&mut c), at("project.st", 8));
    call_ok(&mut c, "dbg", json!({"breakpoints": []}));

    // From ST's last statement: Python's first line, in the same tick.
    assert_eq!(step(&mut c, "over"), at("super.py", 6));
    assert!(value(&mut c, &twice) == 2 && value(&mut c, &runs) == 0);
    assert_eq!(step(&mut c, "line"), at("super.py", 7));
    // From Python's last line: the next tick's first ST statement.
    assert_eq!(step(&mut c, "line"), at("project.st", 7));
    assert!(value(&mut c, &n) == 1 && value(&mut c, &runs) == 1);
    assert_eq!(step(&mut c, "over"), at("project.st", 8));
    assert_eq!(value(&mut c, &n), 2);

    // On: back to RUN, and every tick since ran whole and once in both
    // languages - each one's own count says so.
    call_ok(&mut c, "dbg", json!({"resume": true}));
    run_on_after_resume(&mut c);
    call_ok(&mut c, "stop", Value::Null);
    let ticks = value(&mut c, &n);
    assert!(ticks > 5, "{ticks}");
    assert_eq!(value(&mut c, &twice), 2 * ticks);
    assert_eq!(
        value(&mut c, &runs),
        ticks,
        "Python's task and ST's ran a different number of ticks"
    );
}

#[test]
fn test_a_stop_drains_a_module_stopped_in_either_language() {
    let Some((compiler, environment)) = iecf_and_debug_environment() else {
        return;
    };
    for (file, line) in [("project.st", 7), ("super.py", 7)] {
        let engine = start_engine();
        let tmp = tempfile::tempdir().unwrap();
        let (wasm, _) = build(tmp.path(), &compiler, &environment, &["--debug"]);
        let (mut c, _) = debugging(&engine, &wasm);
        call_ok(
            &mut c,
            "dbg",
            json!({"breakpoints": [{"file": file, "line": line}]}),
        );
        call_ok(&mut c, "run", Value::Null);
        assert_eq!(paused_at(&mut c), at(file, line), "{file}:{line}");
        let r = c.call("stop", Value::Null);
        assert!(
            ok(&r),
            "{file}:{line}: a stop from a suspension drains it: {r}"
        );
        assert_eq!(
            c.call("status", Value::Null)["state"],
            json!("STOP"),
            "{file}:{line}"
        );
    }
}

#[test]
fn test_a_plain_build_of_both_has_no_debugger() {
    let Some((compiler, environment)) = iecf_and_debug_environment() else {
        return;
    };
    let tmp = tempfile::tempdir().unwrap();
    let (wasm, _) = build(tmp.path(), &compiler, &environment, &[]);
    let blob = std::fs::read(&wasm).unwrap();
    assert!(
        !contains_bytes(&blob, b"wasmplc.debug") && !contains_bytes(&blob, b"wasmplc_dbg_resume")
    );
}

/// `profile` runs each task by itself, outside the tick: a breakpoint in
/// a Python task does not stop there, where nothing could resume it
/// (wasmplc-core/spec/abi.md §3).
#[test]
fn test_a_profile_runs_through_a_python_breakpoint() {
    let Some((compiler, environment)) = iecf_and_debug_environment() else {
        return;
    };
    let engine = start_engine();
    let tmp = tempfile::tempdir().unwrap();
    let (wasm, _) = build(tmp.path(), &compiler, &environment, &["--debug"]);
    let (mut c, _) = debugging(&engine, &wasm);
    call_ok(
        &mut c,
        "dbg",
        json!({"breakpoints": [{"file": "project.st", "line": 7},
                               {"file": "super.py", "line": 6}]}),
    );
    let r = call_ok(&mut c, "profile", json!({"cycles": 3}));
    let calls: Vec<Value> = r["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["calls"].clone())
        .collect();
    assert_eq!(calls, [json!(3), json!(3)]);
    assert_ne!(c.call("status", Value::Null)["state"], json!("PAUSE"));
    // And the breakpoints are still the tick's.
    call_ok(&mut c, "run", Value::Null);
    assert_eq!(paused_at(&mut c), at("project.st", 7));
    assert_eq!(resume(&mut c), at("super.py", 6));
}
