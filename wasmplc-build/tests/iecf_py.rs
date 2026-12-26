//! test_iecf_py.py, ported with its names: Python tasks in a module iecf
//! builds (wasmplc-core/spec/abi-revision.md §11, step 7;
//! wasmplc-toolchain/wasmplc-build/IECF.md).
//!
//! The same pipeline as test_py_tasks - real mpy-cross, a real wasm-opt
//! pass, a real scan engine - with iecf in matiec's place. The numbers
//! are exact, as there: Python tasks share the glue's tick, the greatest
//! common divisor of every TASK's interval.
//!
//! One number is not matiec's, on purpose. iecf's code uses the process
//! image in place, so a Python task - which runs after the IEC tasks of
//! its tick - reads what they wrote in THAT tick. With matiec it reads
//! the image as last published, a scan behind.
//!
//! Skips, saying so, without iecf or the Python externals (the
//! `iecf_bin`, `mpy_env` and `debug_env` fixtures).

#[path = "support/scan_run.rs"]
mod scan_run;
mod support;

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use scan_run::*;
use serde_json::{json, Value};
use support::{installed_compiler, mpy_environment, run_build, said, toolchain_dir, Compiler};

/// What a build is told besides its flags: (name, value) pairs.
type Environment = Vec<(String, String)>;

/// iecf and the Python externals, or None after saying why the test
/// skips.
fn iecf_and(environment: fn() -> Result<Environment, String>) -> Option<(Compiler, Environment)> {
    let compiler = match installed_compiler("iecf") {
        Ok(compiler) => compiler,
        Err(why) => {
            eprintln!("skipped: {why}");
            return None;
        }
    };
    match environment() {
        Ok(environment) => Some((compiler, environment)),
        Err(why) => {
            eprintln!("skipped: {why}");
            None
        }
    }
}

/// `source` built with `config` and the Python files, asserting it built
/// (`_build` with check=True).
fn build(
    out: &Path,
    compiler: &Compiler,
    environment: &[(String, String)],
    source: &Path,
    config: &Path,
    py: &[PathBuf],
) {
    let mut args: Vec<OsString> = vec!["st".into(), source.into(), "-o".into(), out.into()];
    args.extend(compiler.flags.iter().map(OsString::from));
    args.extend(["--config".into(), config.into()]);
    for file in py {
        args.extend(["--py".into(), file.into()]);
    }
    let output = run_build(args, environment);
    assert!(output.status.success(), "{}", said(&output));
}

/// project.st, the Python files and wasmplc.json in `dir`: their paths,
/// the source and the configuration first (`_project`).
fn project(
    dir: &Path,
    st: &str,
    files: &[(&str, &str)],
    tasks: Value,
    instances: Value,
) -> (PathBuf, PathBuf, Vec<PathBuf>) {
    std::fs::write(dir.join("project.st"), st).unwrap();
    for (name, text) in files {
        std::fs::write(dir.join(name), text).unwrap();
    }
    std::fs::write(
        dir.join("wasmplc.json"),
        json!({"config": {
            "name": "Config0", "resource": "Res0", "tasks": tasks, "instances": instances,
        }})
        .to_string(),
    )
    .unwrap();
    (
        dir.join("project.st"),
        dir.join("wasmplc.json"),
        files.iter().map(|(name, _)| dir.join(name)).collect(),
    )
}

fn activate_cold(c: &mut Client) {
    call_ok(c, "activate", json!({"slot": "A", "mode": "cold"}));
}

/// The ST task latches and counts at 10 ms, the Python task runs every 50
/// ms on the same tick, writes an M-area setpoint and toggles a Q bit ST
/// never touches, and keeps a RETAIN key in the retain region.
#[test]
fn test_py_task_pipeline() {
    let Some((compiler, environment)) = iecf_and(mpy_environment) else {
        return;
    };
    let engine = start_engine();
    let tmp = tempfile::tempdir().unwrap();
    let examples = toolchain_dir().join("examples");
    let out = tmp.path().join("demo_py.wasm");
    build(
        &out,
        &compiler,
        &environment,
        &examples.join("demo_py.st"),
        &examples.join("demo_py.wasmplc.json"),
        &[examples.join("demo_py_super.py")],
    );

    let mut c = engine.client();
    let r = load(&mut c, "A", &out);
    assert_eq!(
        r["identity"]["toolchain"]["compiler"]["name"],
        json!("iecf")
    );
    let by_name = symbols_by_name(&mut c, "A");
    let (start, lamp) = (&by_name["START"], &by_name["LAMP"]);
    let (counter, setpoint, total) = (&by_name["COUNTER"], &by_name["SETPOINT"], &by_name["TOTAL"]);
    activate_cold(&mut c);

    // Python's task after the IEC ones, as with matiec.
    assert_eq!(
        c.call("status", Value::Null)["tasks"],
        json!([
            {"name": "FAST", "interval_us": 10000, "divisor": 1, "priority": 0},
            {"name": "super", "interval_us": 50000, "divisor": 5},
        ])
    );
    assert!(ok(&write_bool(&mut c, start, true)));

    // The RETAIN key is a retain symbol under the Python task's instance.
    assert_eq!(total["path"], json!("RES0.SUPER_INST.TOTAL"));
    assert!(total["flags"] == json!(["retain"]) && total["type"] == json!("DINT"));

    // 500 scans of 1 ms are ticks 0..49: the counter is 50. Python runs
    // on ticks 0, 5, ..., 45, AFTER the ST task of the tick, and reads
    // the image the ST task just wrote: 46 at tick 45, so the setpoint is
    // 92 (matiec's, a scan behind: 90). Ten toggles leave the lamp off;
    // the key is its cold default 5 and one more a run.
    call_ok(&mut c, "step", json!({"cycles": 500}));
    let s = snap(&mut c);
    assert_eq!(i32_at(&s.pi, counter), 50);
    assert_eq!(i32_at(&s.pi, setpoint), 92);
    assert_eq!(read_bool(&s.pi, lamp), 0);
    assert_eq!(i32_at(&s.retain, total), 15);

    // One more Python period: tick 50, the counter 51 when it reads.
    call_ok(&mut c, "step", json!({"cycles": 50}));
    let s = snap(&mut c);
    assert_eq!(i32_at(&s.pi, setpoint), 102);
    assert_eq!(read_bool(&s.pi, lamp), 1, "ST wrote over Python's Q bit");
    assert_eq!(i32_at(&s.retain, total), 16);
}

/// No ST at all: iecf takes a RESOURCE whose tasks have no program, so
/// nothing is put there for it - no idle PROGRAM, as matiec needs.
#[test]
fn test_python_only_project_at_scan_rate() {
    let Some((compiler, environment)) = iecf_and(mpy_environment) else {
        return;
    };
    let engine = start_engine();
    let tmp = tempfile::tempdir().unwrap();
    let (source, config, py) = project(
        tmp.path(),
        "",
        &[
            (
                "fastio.py",
                "RETAIN = {\"n_fast\": \"DINT\"}\ndef scan():\n    retain.n_fast = retain.n_fast + 1\n",
            ),
            (
                "housekeeping.py",
                "RETAIN = {\"n_slow\": \"DINT\"}\ndef scan():\n    retain.n_slow = retain.n_slow + 1\n",
            ),
        ],
        json!([{"name": "fast", "interval_us": 1000, "priority": 0},
               {"name": "slow", "interval_us": 4000, "priority": 1}]),
        json!([{"name": "fast_inst", "pou": "fastio", "task": "fast"},
               {"name": "slow_inst", "pou": "housekeeping", "task": "slow"}]),
    );
    let out = tmp.path().join("pyonly.wasm");
    build(&out, &compiler, &environment, &source, &config, &py);

    let mut c = engine.client();
    load(&mut c, "A", &out);
    let by_path = symbols_by_path(&mut c, "A");
    // BTreeMap keys are sorted, as the Python's sorted().
    assert_eq!(
        by_path.keys().collect::<Vec<_>>(),
        ["RES0.FAST_INST.N_FAST", "RES0.SLOW_INST.N_SLOW"]
    );
    activate_cold(&mut c);
    assert_eq!(
        c.call("status", Value::Null)["tasks"],
        json!([
            {"name": "fast", "interval_us": 1000, "divisor": 1},
            {"name": "slow", "interval_us": 4000, "divisor": 4},
        ])
    );
    call_ok(&mut c, "step", json!({"cycles": 100}));
    let s = snap(&mut c);
    assert_eq!(i32_at(&s.retain, &by_path["RES0.FAST_INST.N_FAST"]), 100);
    assert_eq!(i32_at(&s.retain, &by_path["RES0.SLOW_INST.N_SLOW"]), 25);
}

/// Python at 10 ms beside ST at 30 ms: the tick is their greatest common
/// divisor, the Python task's interval, though the glue runs only the ST
/// task itself.
#[test]
fn test_python_faster_than_iec() {
    let Some((compiler, environment)) = iecf_and(mpy_environment) else {
        return;
    };
    let engine = start_engine();
    let tmp = tempfile::tempdir().unwrap();
    let (source, config, py) = project(
        tmp.path(),
        "PROGRAM main\nVAR\n    n : DINT;\nEND_VAR\nn := n + 1;\nEND_PROGRAM\n",
        &[(
            "quick.py",
            "RETAIN = {\"n_py\": \"DINT\"}\ndef scan():\n    retain.n_py = retain.n_py + 1\n",
        )],
        json!([{"name": "pyfast", "interval_us": 10000, "priority": 0},
               {"name": "stslow", "interval_us": 30000, "priority": 1}]),
        json!([{"name": "py_inst", "pou": "quick", "task": "pyfast"},
               {"name": "main_inst", "pou": "main", "task": "stslow"}]),
    );
    let out = tmp.path().join("pyfast.wasm");
    build(&out, &compiler, &environment, &source, &config, &py);

    let mut c = engine.client();
    load(&mut c, "A", &out);
    activate_cold(&mut c);
    assert_eq!(
        c.call("status", Value::Null)["tasks"],
        json!([
            {"name": "STSLOW", "interval_us": 30000, "divisor": 3, "priority": 1},
            {"name": "pyfast", "interval_us": 10000, "divisor": 1},
        ])
    );
    let r = call_ok(&mut c, "profile", json!({"cycles": 6}));
    let calls: std::collections::BTreeMap<String, Value> = r["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| (t["name"].as_str().unwrap().to_owned(), t["calls"].clone()))
        .collect();
    assert_eq!(
        calls,
        [
            ("STSLOW".to_owned(), json!(2)),
            ("pyfast".to_owned(), json!(6))
        ]
        .into_iter()
        .collect()
    );
}

/// A Python key is carried by path and type like any retained variable,
/// beside an ST one, and an added key arrives at its default.
#[test]
fn test_py_retain_migrates_across_online_change() {
    let Some((compiler, environment)) = iecf_and(mpy_environment) else {
        return;
    };
    let engine = start_engine();
    let tmp = tempfile::tempdir().unwrap();
    let st =
        "PROGRAM main\nVAR RETAIN\n    kept : DINT;\nEND_VAR\nkept := kept + 1;\nEND_PROGRAM\n";
    let tasks = json!([{"name": "fast", "interval_us": 10000, "priority": 0},
                       {"name": "super", "interval_us": 50000, "priority": 1}]);
    let instances = json!([{"name": "main_inst", "pou": "main", "task": "fast"},
                           {"name": "super_inst", "pou": "sup", "task": "super"}]);

    let build_version = |body: &str, name: &str| -> PathBuf {
        let work = tmp.path().join(name);
        std::fs::create_dir(&work).unwrap();
        let (source, config, py) = project(
            &work,
            st,
            &[("sup.py", body)],
            tasks.clone(),
            instances.clone(),
        );
        build(
            &work.join("out.wasm"),
            &compiler,
            &environment,
            &source,
            &config,
            &py,
        );
        work.join("out.wasm")
    };

    let v1 = build_version(
        "RETAIN = {\"total\": (\"DINT\", 5)}\ndef scan():\n    retain.total = retain.total + 1\n",
        "v1",
    );
    let v2 = build_version(
        "RETAIN = {\"total\": (\"DINT\", 5), \"high_water\": (\"REAL\", 1.5)}\n\
         def scan():\n    retain.total = retain.total + 1\n",
        "v2",
    );

    let mut c = engine.client();
    load(&mut c, "A", &v1);
    activate_cold(&mut c);
    call_ok(&mut c, "step", json!({"cycles": 500})); // ST 50 runs, Python 10

    load(&mut c, "B", &v2);
    let r = call_ok(&mut c, "activate", json!({"slot": "B", "mode": "online"}));
    let carried = r["retain"]["carried"].as_array().unwrap();
    assert!(
        carried.contains(&json!("RES0.SUPER_INST.TOTAL"))
            && carried.contains(&json!("RES0.MAIN_INST.KEPT")),
        "{r}"
    );
    assert!(
        r["retain"]["added"]
            .as_array()
            .unwrap()
            .contains(&json!("RES0.SUPER_INST.HIGH_WATER")),
        "{r}"
    );

    let by_name = symbols_by_name(&mut c, "B");
    let s = snap(&mut c);
    assert_eq!(i32_at(&s.retain, &by_name["TOTAL"]), 15);
    assert_eq!(i32_at(&s.retain, &by_name["KEPT"]), 50);
    assert_eq!(f32_at(&s.retain, &by_name["HIGH_WATER"]), 1.5);

    call_ok(&mut c, "step", json!({"cycles": 50}));
    let s = snap(&mut c);
    assert_eq!(i32_at(&s.retain, &by_name["TOTAL"]), 16);
    assert_eq!(i32_at(&s.retain, &by_name["KEPT"]), 55);
}

#[test]
fn test_an_uncaught_exception_is_a_fault_with_its_traceback() {
    let Some((compiler, environment)) = iecf_and(mpy_environment) else {
        return;
    };
    let engine = start_engine();
    let tmp = tempfile::tempdir().unwrap();
    let (source, config, py) = project(
        tmp.path(),
        "PROGRAM main\nVAR\n    n : DINT;\nEND_VAR\nn := n + 1;\nEND_PROGRAM\n",
        &[(
            "sup.py",
            "RETAIN = {\"runs\": \"DINT\"}\ndef scan():\n    retain.runs = retain.runs + 1\n    \
             if retain.runs == 3:\n        raise ValueError('third run')\n",
        )],
        json!([{"name": "fast", "interval_us": 10000, "priority": 0},
               {"name": "super", "interval_us": 10000, "priority": 1}]),
        json!([{"name": "main_inst", "pou": "main", "task": "fast"},
               {"name": "super_inst", "pou": "sup", "task": "super"}]),
    );
    let out = tmp.path().join("raises.wasm");
    build(&out, &compiler, &environment, &source, &config, &py);
    let mut c = engine.client();
    load(&mut c, "A", &out);
    activate_cold(&mut c);
    c.call("step", json!({"cycles": 100}));
    let status = c.call("status", Value::Null);
    assert_eq!(status["state"], json!("FAULT"), "{status}");
    let log = c.call("log", json!({"since": 0}));
    let text = log["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["text"].as_str().unwrap_or(""))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        text.contains("ValueError: third run") && text.contains("File \"sup.py\", line 5"),
        "{text}"
    );
}

/// With Python in the module its log ring is the one there is: the glue
/// says an IEC fault's POU and line into it.
#[test]
fn test_an_iec_fault_beside_python_is_said_in_the_same_ring() {
    let Some((compiler, environment)) = iecf_and(mpy_environment) else {
        return;
    };
    let engine = start_engine();
    let tmp = tempfile::tempdir().unwrap();
    let (source, config, py) = project(
        tmp.path(),
        "PROGRAM main\nVAR\n    n : DINT;\n    d : DINT;\nEND_VAR\nn := n + 1;\n\
         IF n > 3 THEN\n    n := 100 / d;\nEND_IF;\nEND_PROGRAM\n",
        &[("sup.py", "def scan():\n    pass\n")],
        json!([{"name": "fast", "interval_us": 10000, "priority": 0},
               {"name": "super", "interval_us": 10000, "priority": 1}]),
        json!([{"name": "main_inst", "pou": "main", "task": "fast"},
               {"name": "super_inst", "pou": "sup", "task": "super"}]),
    );
    let out = tmp.path().join("divides.wasm");
    build(&out, &compiler, &environment, &source, &config, &py);
    let mut c = engine.client();
    load(&mut c, "A", &out);
    activate_cold(&mut c);
    c.call("step", json!({"cycles": 100}));
    let status = c.call("status", Value::Null);
    assert_eq!(status["state"], json!("FAULT"), "{status}");
    assert_eq!(
        status["fault_reason"],
        json!("division by zero in MAIN, line 8")
    );
}

/// Statement stepping (spec/debugging.md 2b) in a module iecf built: the
/// glue holds the tick a breakpoint suspended and its time, and takes it
/// as done when the resume finished it - the scenario py_debug drives
/// against matiec's, to the same exact ticks.
#[test]
fn test_breakpoint_step_resume_keeps_ticks_exact() {
    let Some((compiler, environment)) = iecf_and(debug_environment) else {
        return;
    };
    let tmp = tempfile::tempdir().unwrap();
    let (source, config, py) = project(
        tmp.path(),
        "",
        &[("Blink.py", BLINK_PY)],
        json!([{"name": "loop", "interval_us": 100000, "priority": 0}]),
        json!([{"name": "loop_inst", "pou": "Blink", "task": "loop"}]),
    );
    let io_map = tmp.path().join("io_map.json");
    std::fs::write(&io_map, IO_MAP).unwrap();
    let out = tmp.path().join("Blink.wasm");
    let mut args: Vec<OsString> = vec!["st".into(), source.into(), "-o".into(), out.clone().into()];
    args.extend(compiler.flags.iter().map(OsString::from));
    args.extend([
        "--config".into(),
        config.into(),
        "--py".into(),
        py[0].clone().into(),
        "--py-debug".into(),
        "--io-map".into(),
        io_map.into(),
    ]);
    let output = run_build(args, &environment);
    assert!(output.status.success(), "{}", said(&output));
    drive("blinker", &out);
}
