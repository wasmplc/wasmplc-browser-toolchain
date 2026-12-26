//! test_py_debug.py, ported with its names: statement-level Python
//! stepping (spec/debugging.md 2b, TODO.md's G0/G1), verified the house
//! way - a REAL --py-debug build (debug embed tree, settrace hooks,
//! the stop by replay) instantiated headless in Node with zero imports,
//! exactly how the browser simulator runs a module, and driven through
//! pause/step/resume by py_debug_drive.js (which stays JavaScript: it is
//! the simulator's side).
//!
//! The assertions are exact, not approximate: a pause suspends mid-tick
//! and the resume completes that tick out-of-band, so a single lost or
//! doubled tick shows up as a shifted blink strip.
//!
//! Each test runs once per installed compiler; without the Python
//! externals it skips, saying so (the `mpy_env` and `debug_env`
//! fixtures).

#[path = "support/scan_run.rs"]
mod scan_run;
mod support;

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use scan_run::*;
use serde_json::{json, Value};
use support::{for_each_compiler, mpy_environment, run_build, said, Compiler};

// Line numbers are load-bearing (the driver asserts them): 6 is
// `return y * 2` inside helper, 11 the call site, 12 the line a step-out
// lands on (there must BE a line after the call - a line-granular stepper
// has nowhere to stop when the call is the body's last line), 13 the
// raise.
const STEPS_PY: &str = "count = 0


def helper(x):
    y = x + 1
    return y * 2


def scan():
    global count
    count = helper(count)
    if count == 14:
        raise RuntimeError(\"boom\")
";

/// The debug environment, or None after saying why the test skips.
fn debug_or_skip() -> Option<Vec<(String, String)>> {
    match debug_environment() {
        Ok(environment) => Some(environment),
        Err(why) => {
            eprintln!("skipped: {why}");
            None
        }
    }
}

/// What a build is told: the compiler's environment (the `compiler`
/// fixture set it for the run), then the Python externals.
fn build_environment(compiler: &Compiler, extra: &[(String, String)]) -> Vec<(String, String)> {
    compiler.environment.iter().chain(extra).cloned().collect()
}

/// A python-only --py-debug project: the build injects the reserved idle
/// PROGRAM, so the debugger is exercised on the principal-language shape,
/// not a special case.
fn build_debug(
    dir: &Path,
    compiler: &Compiler,
    environment: &[(String, String)],
    py_name: &str,
    py_body: &str,
    interval_us: u64,
    io_map: Option<&str>,
) -> PathBuf {
    std::fs::write(dir.join("project.st"), "").unwrap();
    std::fs::write(dir.join(py_name), py_body).unwrap();
    let stem = py_name.rsplit_once('.').map_or(py_name, |(stem, _)| stem);
    std::fs::write(
        dir.join("wasmplc.json"),
        format!(
            "{{\"config\": {{\"name\": \"Config0\", \"resource\": \"Res0\",\
             \"tasks\": [{{\"name\": \"loop\", \"interval_us\": {interval_us}, \"priority\": 0}}],\
             \"instances\": [{{\"name\": \"loop_inst\", \"pou\": \"{stem}\", \"task\": \"loop\"}}]}}}}"
        ),
    )
    .unwrap();
    let out = dir.join(format!("{stem}.wasm"));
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
        dir.join(py_name).into(),
        "--py-debug".into(),
    ]);
    if let Some(io_map) = io_map {
        std::fs::write(dir.join("io_map.json"), io_map).unwrap();
        args.extend(["--io-map".into(), dir.join("io_map.json").into()]);
    }
    let output = run_build(args, &build_environment(compiler, environment));
    assert!(
        output.status.success(),
        "[{}] {}",
        compiler.name,
        said(&output)
    );
    out
}

/// The G1 exit criterion: a breakpoint in Blink.py suspends scan(), the
/// host reads file:line, enumerates the frame's globals, steps a line
/// (the io write is visible mid-statement - write-through), the resume
/// completes the interrupted tick, and the 1 s blink strip stays EXACT
/// across the pause. Then a second pause at tick 40 reads ticks=40 - the
/// mechanism is reusable and nothing drifted.
#[test]
fn test_breakpoint_step_resume_keeps_ticks_exact() {
    let Some(environment) = debug_or_skip() else {
        return;
    };
    for_each_compiler(&[], |compiler| {
        let tmp = tempfile::tempdir().unwrap();
        let wasm = build_debug(
            tmp.path(),
            compiler,
            &environment,
            "Blink.py",
            BLINK_PY,
            100000,
            Some(IO_MAP),
        );
        drive("blinker", &wasm);
    });
}

/// Composition: a breakpoint INSIDE a callee reports depth 1 and still
/// enumerates module globals; step-out lands back in scan()'s body at
/// depth 0; and after the pause rounds an uncaught exception still FAULTs
/// cleanly - trap at scan end, traceback with file+line in the log ring
/// (the longjmp path is intact after pauses).
#[test]
fn test_step_out_depth_and_fault_after_pause() {
    let Some(environment) = debug_or_skip() else {
        return;
    };
    for_each_compiler(&[], |compiler| {
        let tmp = tempfile::tempdir().unwrap();
        let wasm = build_debug(
            tmp.path(),
            compiler,
            &environment,
            "steps.py",
            STEPS_PY,
            10000,
            None,
        );
        drive("steps", &wasm);
    });
}

/// The load-bearing refusal (spec/debugging.md 2b): a debug artifact
/// carries a wasmplc.debug section and a REAL scan engine must refuse to
/// load it with the reason named - simulator-only is enforced, not
/// documented. This is what makes bending the simulator's
/// identical-artifact principle safe.
#[test]
fn test_scan_engine_refuses_debug_build() {
    let Some(environment) = debug_or_skip() else {
        return;
    };
    for_each_compiler(&[], |compiler| {
        let engine = start_engine();
        let tmp = tempfile::tempdir().unwrap();
        let wasm = build_debug(
            tmp.path(),
            compiler,
            &environment,
            "solo.py",
            "def scan():\n    pass\n",
            10000,
            None,
        );
        assert!(contains_bytes(
            &std::fs::read(&wasm).unwrap(),
            b"wasmplc.debug"
        ));

        let r = engine
            .client()
            .call("load", json!({"slot": "A", "path": wasm}));
        assert!(!ok(&r), "a debug build must not load in production posture");
        assert_eq!(r["error"]["code"], json!("DEBUG_BUILD"), "{r}");
        assert!(r["error"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("production posture"));
    });
}

/// A production build must not grow debugger surface: no dbg_ctl, no
/// resume export. The debug artifact is a deliberate, separate thing.
#[test]
fn test_debug_flag_off_carries_no_debug_exports() {
    let environment = match mpy_environment() {
        Ok(environment) => environment,
        Err(why) => {
            eprintln!("skipped: {why}");
            return;
        }
    };
    for_each_compiler(&[], |compiler| {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        std::fs::write(dir.join("project.st"), "").unwrap();
        std::fs::write(dir.join("solo.py"), "def scan():\n    pass\n").unwrap();
        std::fs::write(
            dir.join("wasmplc.json"),
            "{\"config\": {\"name\": \"Config0\", \"resource\": \"Res0\",\
             \"tasks\": [{\"name\": \"loop\", \"interval_us\": 10000, \"priority\": 0}],\
             \"instances\": [{\"name\": \"loop_inst\", \"pou\": \"solo\", \"task\": \"loop\"}]}}",
        )
        .unwrap();
        let out = dir.join("solo.wasm");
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
            dir.join("solo.py").into(),
        ]);
        let output = run_build(args, &build_environment(compiler, &environment));
        assert!(
            output.status.success(),
            "[{}] {}",
            compiler.name,
            said(&output)
        );
        let blob = std::fs::read(&out).unwrap();
        assert!(!contains_bytes(&blob, b"wasmplc_dbg_resume"));
        assert!(!contains_bytes(&blob, b"wasmplc_dbg_ctl_offset"));
    });
}

/// spec/debugging.md tier 4 on the REAL binary: maintenance-posture load
/// (allow_debug), breakpoint by file name through the dbg op, the RT loop
/// lands in a first-class PAUSE with the position in status,
/// step/enum/resume behave, run-from-pause is Continue, stop drains, and
/// the `release` pause policy parks the I/O (visible as
/// status.debug.io_paused - the CWDT trip itself is the bench test).
#[test]
fn test_on_device_stepping() {
    let Some(environment) = debug_or_skip() else {
        return;
    };
    for_each_compiler(&[], |compiler| {
        let engine = start_engine();
        let tmp = tempfile::tempdir().unwrap();
        let wasm = build_debug(
            tmp.path(),
            compiler,
            &environment,
            "ticker.py",
            "ticks = 0\n\n\ndef scan():\n    global ticks\n    ticks = ticks + 1\n    ticks = ticks + 0\n",
            10000,
            None,
        );
        let mut c = engine.client();
        let r = c.call(
            "load",
            json!({"slot": "A", "path": wasm, "allow_debug": true}),
        );
        assert!(ok(&r), "{r}");
        call_ok(
            &mut c,
            "activate",
            json!({"slot": "A", "mode": "cold", "pause_policy": "release"}),
        );
        let two_seconds = Duration::from_secs(2);

        // Breakpoints resolve by FILE NAME against the artifact's own list.
        let r = c.call(
            "dbg",
            json!({"breakpoints": [{"file": "nope.py", "line": 1}]}),
        );
        assert!(!ok(&r) && r["error"]["code"] == json!("NOT_FOUND"), "{r}");
        let ticker_6 = json!({"breakpoints": [{"file": "ticker.py", "line": 6}]});
        call_ok(&mut c, "dbg", ticker_6.clone());

        call_ok(&mut c, "run", Value::Null);
        let st = wait_state(&mut c, "PAUSE", two_seconds);
        assert_eq!(
            st["debug"]["paused_at"],
            json!({"file": "ticker.py", "line": 6, "depth": 0})
        );
        assert_eq!(st["debug"]["pause_policy"], json!("release"));
        assert_eq!(
            st["debug"]["io_paused"],
            json!(true),
            "release policy parks the drivers"
        );

        let r = c.call("dbg", json!({"enum": true}));
        assert!(
            ok(&r) && r["globals"].as_str().unwrap_or("").contains("ticks=0"),
            "{r}"
        );

        // One line: 6 executes, suspend on 7; the enum shows the increment.
        let r = c.call("dbg", json!({"step": "line"}));
        assert!(ok(&r) && r["paused_at"]["line"] == json!(7), "{r}");
        assert!(c.call("dbg", json!({"enum": true}))["globals"]
            .as_str()
            .unwrap_or("")
            .contains("ticks=1"));

        // Clear breakpoints, resume: back to RUN, drivers re-engaged.
        call_ok(&mut c, "dbg", json!({"breakpoints": []}));
        call_ok(&mut c, "dbg", json!({"resume": true}));
        let st = wait_state(&mut c, "RUN", two_seconds);
        assert_eq!(st["debug"]["io_paused"], json!(false));
        assert_eq!(st["debug"]["paused_at"], Value::Null);

        // Pause again; RUN from a suspension is Continue (sim semantics).
        call_ok(&mut c, "dbg", ticker_6.clone());
        wait_state(&mut c, "PAUSE", two_seconds);
        call_ok(&mut c, "dbg", json!({"breakpoints": []}));
        call_ok(&mut c, "run", Value::Null);
        wait_state(&mut c, "RUN", two_seconds);

        // Stop from a suspension DRAINS - the module must never stay wedged.
        call_ok(&mut c, "dbg", ticker_6.clone());
        wait_state(&mut c, "PAUSE", two_seconds);
        call_ok(&mut c, "stop", Value::Null);
        let st = c.call("status", Value::Null);
        assert_eq!(st["state"], json!("STOP"));
        // And the program still runs cleanly afterwards.
        call_ok(&mut c, "run", Value::Null);
        wait_state(&mut c, "RUN", two_seconds);
        call_ok(&mut c, "stop", Value::Null);
    });
}

/// An instrumented measurement lies about the real program - refused with
/// the reason, never silently measured.
#[test]
fn test_budget_refuses_debug_builds() {
    let Some(environment) = debug_or_skip() else {
        return;
    };
    for_each_compiler(&[], |compiler| {
        let engine = start_engine();
        let tmp = tempfile::tempdir().unwrap();
        let wasm = build_debug(
            tmp.path(),
            compiler,
            &environment,
            "solo.py",
            "def scan():\n    pass\n",
            10000,
            None,
        );
        let mut c = engine.client();
        call_ok(
            &mut c,
            "load",
            json!({"slot": "A", "path": wasm, "allow_debug": true}),
        );
        let r = c.call("budget", json!({"slot": "A"}));
        assert!(
            !ok(&r) && r["error"]["code"] == json!("NOT_SUPPORTED"),
            "{r}"
        );
        assert!(r["error"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("debug"));
    });
}
