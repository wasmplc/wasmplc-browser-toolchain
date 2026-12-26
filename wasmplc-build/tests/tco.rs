//! test_tco.py, ported: tolerated consecutive overruns, per task
//! (wasmplc-core/spec/abi.md §3b).
//!
//! The scan watchdog catches a scan that never RETURNS. This is the other
//! failure: a task that returns every time, just always later than the
//! period it was given. CODESYS calls the count "sensitivity"; here it is
//! TCO.
//!
//! Needs a real IEC compiler, because the whole mechanism rests on
//! generated code - wasmplc.tasks for the period and names, and the
//! instrumented dispatch that sets the ran-mask. A hand-built C fixture has
//! neither and is skipped by the check entirely, which would make a green
//! test meaningless.
//!
//! These measure real time, so they run one at a time (the Python suite
//! ran every test alone): one lock, held for a whole test.

#[path = "support/scan_run.rs"]
mod scan_run;
mod support;

use std::path::Path;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use scan_run::{Client, ScanEngine};
use serde_json::{json, Value};
use support::{for_each_compiler, run_build, said, Compiler};

static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

fn one_at_a_time() -> MutexGuard<'static, ()> {
    ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner())
}

/// Bounded, so every scan returns - it is just always later than its 1 ms
/// period. Sized well past it so the test does not depend on host speed.
const LATE: &str = "\
PROGRAM heavy_p
VAR i : DINT; acc : DINT; END_VAR
    FOR i := 1 TO 400000 DO
        acc := acc + i;
    END_FOR;
END_PROGRAM

CONFIGURATION Config0
    RESOURCE Res0 ON PLC
        TASK Heavy(INTERVAL := T#1ms, PRIORITY := 0);
        PROGRAM Inst0 WITH Heavy : heavy_p;
    END_RESOURCE
END_CONFIGURATION
";

/// Comfortably inside its period, so it must never trip however long it runs.
const PUNCTUAL: &str = "\
PROGRAM light_p
VAR beats : DINT; END_VAR
    beats := beats + 1;
END_PROGRAM

CONFIGURATION Config0
    RESOURCE Res0 ON PLC
        TASK Light(INTERVAL := T#10ms, PRIORITY := 0);
        PROGRAM Inst0 WITH Light : light_p;
    END_RESOURCE
END_CONFIGURATION
";

fn build(source: &str, compiler: &Compiler, dir: &Path, name: &str) -> std::path::PathBuf {
    let src = dir.join(format!("{name}.st"));
    std::fs::write(&src, source).unwrap();
    let out = dir.join(format!("{name}.wasm"));
    let mut args: Vec<String> = vec![
        "st".into(),
        src.display().to_string(),
        "-o".into(),
        out.display().to_string(),
    ];
    args.extend(compiler.flags.iter().cloned());
    args.extend([
        "--name".into(),
        name.into(),
        "--version".into(),
        "0.1.0".into(),
    ]);
    let output = run_build(args, &compiler.environment);
    assert!(output.status.success(), "{}", said(&output));
    out
}

/// A scan engine with `--tco <tco>` and `extra` arguments, `module` loaded,
/// activated and running.
fn run(module: &Path, tco: u32, dt_us: u32, extra: &[&str]) -> (ScanEngine, Client) {
    let mut args = vec!["--tco".to_owned(), tco.to_string()];
    args.extend(extra.iter().map(|a| a.to_string()));
    let engine = ScanEngine::builder()
        .dt_us(Some(dt_us))
        .args(args)
        .ready_within(Duration::from_secs(5))
        .start();
    let mut c = engine.client();
    let path = module.display().to_string();
    assert_eq!(
        c.call("load", json!({"slot": "A", "path": path}))["ok"],
        json!(true)
    );
    assert_eq!(
        c.call("activate", json!({"slot": "A", "mode": "cold"}))["ok"],
        json!(true)
    );
    assert_eq!(c.call("run", Value::Null)["ok"], json!(true));
    (engine, c)
}

/// The watchdog out of the way: these are about a scan that RETURNS late,
/// and LATE's takes about the 20 ms the watchdog allows by default (20x
/// the period) - a little under on one machine, a little over on the next,
/// where the engine was ended for a scan that never returns and the test
/// failed on a broken pipe, about one run in two (2026-11-30).
const WATCHDOG_OUT_OF_THE_WAY: [&str; 2] = ["--watchdog-us", "2000000"];

#[test]
fn test_a_chronically_late_task_faults_cleanly() {
    let _alone = one_at_a_time();
    for_each_compiler(&[], |compiler| {
        let tmp = tempfile::tempdir().unwrap();
        let module = build(LATE, compiler, tmp.path(), "late");
        let (mut engine, mut c) = run(&module, 2, 1000, &WATCHDOG_OUT_OF_THE_WAY);
        let mut st = Value::Null;
        for _ in 0..25 {
            std::thread::sleep(Duration::from_millis(200));
            st = c.call("status", Value::Null);
            if st["state"] != json!("RUN") {
                break;
            }
        }
        assert_eq!(
            st["state"],
            json!("FAULT"),
            "a task that never keeps up should not run forever"
        );
        // Named, quantified, and attributed to the task - not "a scan was slow".
        let reason = st["fault_reason"].as_str().expect("a fault reason");
        assert!(reason.contains("HEAVY"), "{reason}");
        assert!(reason.contains("3 consecutive scans"), "{reason}");
        assert_eq!(st["task"]["tco"], json!(2));
        // Clean: the runtime is still up and answering, unlike the hang
        // path which can only end the process.
        assert!(engine.poll().is_none());
        assert_eq!(c.call("status", Value::Null)["ok"], json!(true));
    });
}

#[test]
fn test_a_punctual_task_is_never_faulted() {
    let _alone = one_at_a_time();
    for_each_compiler(&[], |compiler| {
        let tmp = tempfile::tempdir().unwrap();
        let module = build(PUNCTUAL, compiler, tmp.path(), "punctual");
        let (_engine, mut c) = run(&module, 1, 1000, &WATCHDOG_OUT_OF_THE_WAY);
        std::thread::sleep(Duration::from_secs(2));
        let st = c.call("status", Value::Null);
        assert_eq!(
            st["state"],
            json!("RUN"),
            "punctual task faulted: {}",
            st["fault_reason"]
        );
        assert!(st["fault_reason"].is_null());
        assert!(st["scan_count"].as_u64().unwrap() > 100);
    });
}

#[test]
fn test_tco_zero_disables_the_check() {
    let _alone = one_at_a_time();
    for_each_compiler(&[], |compiler| {
        let tmp = tempfile::tempdir().unwrap();
        let module = build(LATE, compiler, tmp.path(), "late0");
        let (_engine, mut c) = run(&module, 0, 1000, &WATCHDOG_OUT_OF_THE_WAY);
        std::thread::sleep(Duration::from_millis(1500));
        let st = c.call("status", Value::Null);
        assert_eq!(
            st["state"],
            json!("RUN"),
            "--tco 0 should tolerate anything that returns"
        );
        assert!(
            st["task"]["overruns"].as_u64().unwrap() > 0,
            "the overruns are still counted, just not judged"
        );
    });
}

/// A task whose INTERVAL is shorter than the scan engine's period executes
/// many times inside one scan (the glue's catch-up loop). Charging all of
/// them against one period faulted a healthy task - this is that
/// regression, with the two runs side by side so the difference is visibly
/// the driving period and nothing about the program.
const MANY_PER_SCAN: &str = "\
PROGRAM work_p
VAR i : DINT; acc : DINT; END_VAR
    FOR i := 1 TO 30000 DO
        acc := acc + i;
    END_FOR;
END_PROGRAM

CONFIGURATION Config0
    RESOURCE Res0 ON PLC
        TASK Work(INTERVAL := T#1ms, PRIORITY := 0);
        PROGRAM Inst0 WITH Work : work_p;
    END_RESOURCE
END_CONFIGURATION
";

#[test]
fn test_many_executions_in_one_scan_is_not_an_overrun() {
    // Each execution meets its 1 ms period; ten of them land in one 10 ms
    // scan. That is the host's driving period, not the task failing.
    let _alone = one_at_a_time();
    for_each_compiler(&[], |compiler| {
        let tmp = tempfile::tempdir().unwrap();
        let module = build(MANY_PER_SCAN, compiler, tmp.path(), "many");

        let one_scan_us = {
            let (_engine, mut c) = run(&module, 2, 1000, &[]);
            std::thread::sleep(Duration::from_secs(1));
            let st = c.call("status", Value::Null);
            assert_eq!(st["state"], json!("RUN"));
            let one_scan_us = st["task"]["last_us"].as_f64().unwrap();
            assert!(
                one_scan_us < 1000.0,
                "fixture must fit its period to prove anything: {one_scan_us} us"
            );
            one_scan_us
        };

        let (_engine, mut c) = run(&module, 2, 10000, &[]);
        std::thread::sleep(Duration::from_millis(1500));
        let st = c.call("status", Value::Null);
        assert_eq!(
            st["state"],
            json!("RUN"),
            "a task meeting its own period must not fault because the host \
             batches ten of its executions into one scan: {}",
            st["fault_reason"]
        );
        assert!(
            st["task"]["last_us"].as_f64().unwrap() > one_scan_us * 5.0,
            "the batching should be visible in the scan time"
        );
    });
}
