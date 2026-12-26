//! test_matiec_py_debug_regions.py, ported with its names: what a host
//! reads while a module matiec built stands at a Python breakpoint, and
//! that the tick it stopped in is whole afterwards
//! (wasmplc-core/spec/abi.md §2b; wasmplc-toolchain/wasmplc-build/MATIEC.md).
//!
//! The build is told `--compiler matiec`. The Python gave only
//! `--matiec-bin`/`--matiec-lib`, so its compiler was whatever
//! WASMPLC_COMPILER held in the run, else iecf - run alone, it built with
//! iecf and failed on matiec's "a scan behind". These tests are of
//! matiec, so they name it.
//!
//! Skips, saying so, without matiec or the Python externals (the
//! `matiec_paths` and `debug_env` fixtures).

#[path = "support/scan_run.rs"]
mod scan_run;
mod support;

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use scan_run::*;
use serde_json::{json, Value};
use support::{installed_compiler, run_build, said, Compiler};

// `once` is written in tick 0 only: a tick that lost its writes shows.
const ST: &str = "PROGRAM main
VAR
    n : INT;
END_VAR
VAR
    once AT %QX0.1 : BOOL;
    out AT %QW2 : INT;
END_VAR

n := n + 1;
IF n = 1 THEN
    once := TRUE;
END_IF;
out := n;
END_PROGRAM
";

const PY: &str = "seen = 0

def scan():
    global seen
    seen = seen + 1
";

// Line 5 is the breakpoint's; what follows it takes milliseconds.
const SLOW_PY: &str = "seen = 0

def scan():
    global seen
    seen = seen + 1
    for i in range(600):
        pass
";

/// matiec and the debug environment, or None after saying why the test
/// skips.
fn matiec_and_debug_environment() -> Option<(Compiler, Vec<(String, String)>)> {
    let compiler = match installed_compiler("matiec") {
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

fn build(dir: &Path, compiler: &Compiler, environment: &[(String, String)], py: &str) -> PathBuf {
    std::fs::write(dir.join("project.st"), ST).unwrap();
    std::fs::write(dir.join("super.py"), py).unwrap();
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
        "--py-debug".into(),
    ]);
    let output = run_build(args, environment);
    assert!(output.status.success(), "{}", said(&output));
    out
}

fn at_line_5() -> Value {
    json!({"file": "super.py", "line": 5, "depth": 0})
}

#[test]
fn test_a_tick_stopped_in_python_is_whole() {
    let Some((compiler, environment)) = matiec_and_debug_environment() else {
        return;
    };
    let engine = start_engine();
    let tmp = tempfile::tempdir().unwrap();
    let wasm = build(tmp.path(), &compiler, &environment, PY);
    let mut c = engine.client();
    call_ok(
        &mut c,
        "load",
        json!({"slot": "A", "path": wasm, "allow_debug": true}),
    );
    let by_name = symbols_by_name(&mut c, "A");
    let (n, once, out) = (&by_name["N"], &by_name["ONCE"], &by_name["OUT"]);
    call_ok(
        &mut c,
        "activate",
        json!({"slot": "A", "mode": "cold", "pause_policy": "hold"}),
    );
    call_ok(
        &mut c,
        "dbg",
        json!({"breakpoints": [{"file": "super.py", "line": 5}]}),
    );
    call_ok(&mut c, "run", Value::Null);
    assert_eq!(paused_at(&mut c), at_line_5());

    // At the stop: the regions hold what the IEC task of the tick left.
    // The image does not yet - Python reads it as last published, a scan
    // behind, and goes on reading the same after the stop.
    let s = snap(&mut c);
    assert_eq!(i16_at(&s.aux, n), 1);
    assert_eq!(i16_at(&s.pi, out), 0);

    // On, one tick: the resume finishes the tick and the image has it.
    call_ok(&mut c, "dbg", json!({"step": "line"}));
    assert_eq!(paused_at(&mut c), at_line_5());
    let s = snap(&mut c);
    assert_eq!(i16_at(&s.aux, n), 2);
    assert_eq!(i16_at(&s.pi, out), 1);
    assert_eq!(
        read_bool(&s.pi, once),
        1,
        "the tick the breakpoint stopped lost what ST wrote to %Q in it"
    );

    call_ok(&mut c, "dbg", json!({"breakpoints": []}));
    call_ok(&mut c, "dbg", json!({"resume": true}));
    run_on_after_resume(&mut c);
    call_ok(&mut c, "stop", Value::Null);
    let s = snap(&mut c);
    let ticks = i16_at(&s.aux, n);
    assert!(ticks > 5, "{ticks}");
    assert_eq!(i16_at(&s.pi, out), ticks);
    assert_eq!(read_bool(&s.pi, once), 1);
}

/// `profile` runs each task by itself, outside the tick: a breakpoint in
/// a Python task does not stop there, where nothing could resume it
/// (wasmplc-core/spec/abi.md §3). A run that stopped would come back at
/// once, and be timed as if it were the task.
#[test]
fn test_a_profile_runs_through_a_python_breakpoint() {
    let Some((compiler, environment)) = matiec_and_debug_environment() else {
        return;
    };
    let engine = start_engine();
    let tmp = tempfile::tempdir().unwrap();
    let wasm = build(tmp.path(), &compiler, &environment, SLOW_PY);
    let mut c = engine.client();
    call_ok(
        &mut c,
        "load",
        json!({"slot": "A", "path": wasm, "allow_debug": true}),
    );
    call_ok(
        &mut c,
        "activate",
        json!({"slot": "A", "mode": "cold", "pause_policy": "hold"}),
    );
    call_ok(
        &mut c,
        "dbg",
        json!({"breakpoints": [{"file": "super.py", "line": 5}]}),
    );
    let r = call_ok(&mut c, "profile", json!({"cycles": 3}));
    let calls: Vec<Value> = r["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["calls"].clone())
        .collect();
    assert_eq!(calls, [json!(3), json!(3)]);
    assert!(
        r["tasks"][1]["min_us"].as_f64().unwrap_or(0.0) > 500.0,
        "the Python task's run was cut short at the breakpoint: {r}"
    );
    assert_ne!(c.call("status", Value::Null)["state"], json!("PAUSE"));
    // And the breakpoint is still the tick's.
    call_ok(&mut c, "run", Value::Null);
    assert_eq!(paused_at(&mut c), at_line_5());
}
