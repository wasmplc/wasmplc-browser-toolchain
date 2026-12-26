//! task_config::generate_configuration (spec/task-config.md Phase 0),
//! test_config_gen.py's direct half: the exact text of the CONFIGURATION
//! block generated from the structured task model, and what it refuses -
//! then real builds of a POU-only source with a generated CONFIGURATION,
//! run on the scan engine (the same dispatch check as
//! test_multitask_timing, but proving the *generated* block works), and
//! `wasmplc-build configuration`, the generated CONFIGURATION alone.

#[path = "support/scan_run.rs"]
mod scan_run;
mod support;

use std::path::Path;
use std::process::{Command, Output};

use serde_json::{json, Map, Value};
use wasmplc_modkit::wasm_sections::read_custom_section;
use wasmplc_toolchain::task_config::generate_configuration;

fn model(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(object) => object,
        other => panic!("not an object: {other}"),
    }
}

fn single() -> Map<String, Value> {
    model(json!({
        "name": "Config0",
        "resource": "Res0",
        "tasks": [{"name": "task0", "interval_us": 10000, "priority": 0}],
        "instances": [{"name": "instance0", "pou": "Main", "task": "task0"}],
    }))
}

fn two_rates() -> Map<String, Value> {
    model(json!({
        "name": "Config0",
        "resource": "Res0",
        "tasks": [
            {"name": "fast_task", "interval_us": 10000, "priority": 0},
            {"name": "slow_task", "interval_us": 50000, "priority": 1},
        ],
        "instances": [
            {"name": "fast_inst", "pou": "fast_prog", "task": "fast_task"},
            {"name": "slow_inst", "pou": "slow_prog", "task": "slow_task"},
        ],
    }))
}

#[test]
fn test_single_task_text() {
    assert_eq!(
        generate_configuration(&single()).unwrap(),
        "CONFIGURATION Config0\n    RESOURCE Res0 ON PLC\n        \
         TASK task0(INTERVAL := T#10ms, PRIORITY := 0);\n        \
         PROGRAM instance0 WITH task0 : Main;\n    END_RESOURCE\nEND_CONFIGURATION\n"
    );
}

#[test]
fn test_priority_optional_and_grouping() {
    let m = model(json!({
        "tasks": [
            {"name": "t_a", "interval_us": 20000, "priority": null},
            {"name": "t_b", "interval_us": 5000, "priority": 2},
        ],
        "instances": [
            {"name": "i_a", "pou": "A", "task": "t_a"},
            {"name": "i_b", "pou": "B", "task": "t_b"},
        ],
    }));
    let text = generate_configuration(&m).unwrap();
    assert!(text.contains("TASK t_a(INTERVAL := T#20ms);")); // priority omitted when None
    assert!(text.contains("TASK t_b(INTERVAL := T#5ms, PRIORITY := 2);"));
    // all TASK lines precede any PROGRAM line (matiec grammar)
    assert!(text.find("PROGRAM i_a").unwrap() > text.find("TASK t_b").unwrap());
}

#[test]
fn test_sub_ms_uses_us_literal() {
    let m = model(
        json!({"tasks": [{"name": "t", "interval_us": 500, "priority": 0}], "instances": []}),
    );
    assert!(generate_configuration(&m)
        .unwrap()
        .contains("INTERVAL := T#500us"));
}

#[test]
fn test_validation_errors() {
    assert!(generate_configuration(&model(json!({"tasks": [], "instances": []}))).is_err());
    // instance -> unknown task
    assert!(generate_configuration(&model(json!({
        "tasks": [{"name": "t", "interval_us": 1000}],
        "instances": [{"name": "i", "pou": "P", "task": "nope"}],
    })))
    .is_err());
}

/// Validated where it is declared, so a typo fails the build rather than
/// silently leaving a task on the device's deadline.
#[test]
fn test_a_watchdog_deadline_that_is_not_a_positive_number_fails_the_build() {
    let mut m = Value::Object(two_rates());
    m["tasks"][0]["watchdog_us"] = json!(0);
    let error = generate_configuration(&model(m)).unwrap_err();
    assert!(error.to_string().contains("watchdog_us"), "{error}");
}

// ---- real builds + runs ----------------------------------------------------

const POUS: &str = "\
PROGRAM fast_prog
VAR
    counter_fast AT %QD0 : DINT;
END_VAR
counter_fast := counter_fast + 1;
END_PROGRAM

PROGRAM slow_prog
VAR
    counter_slow AT %QD4 : DINT;
END_VAR
counter_slow := counter_slow + 1;
END_PROGRAM
";

/// `wasmplc-build st <source> -o <out> <compiler flags> <rest>`, which
/// must succeed (the Python's `check=True`).
fn build_checked(compiler: &support::Compiler, source: &Path, out: &Path, rest: &[&str]) {
    let mut args: Vec<std::ffi::OsString> =
        vec!["st".into(), source.into(), "-o".into(), out.into()];
    args.extend(compiler.flags.iter().map(Into::into));
    args.extend(rest.iter().map(Into::into));
    let done = support::run_build(args, &compiler.environment);
    assert!(
        done.status.success(),
        "[{}] {}",
        compiler.name,
        support::said(&done)
    );
}

/// The project file the Python wrote with `json.dumps({"config": model})`.
fn write_project(path: &Path, model: Map<String, Value>) {
    std::fs::write(path, json!({ "config": model }).to_string()).unwrap();
}

/// The DINT counters at `paths` after 100 one-millisecond scans of the
/// module, cold-started in slot A.
fn counters_after_100_scans(module: &Path, paths: &[&str]) -> Vec<i32> {
    let engine = scan_run::start_engine();
    let mut c = engine.client();
    scan_run::load(&mut c, "A", module);
    let by_path = scan_run::symbols_by_path(&mut c, "A");
    let symbols: Vec<Value> = paths
        .iter()
        .map(|p| {
            by_path
                .get(*p)
                .unwrap_or_else(|| panic!("no symbol {p}"))
                .clone()
        })
        .collect();
    scan_run::call_ok(&mut c, "activate", json!({"slot": "A", "mode": "cold"}));
    for _ in 0..100 {
        // 100 * 1ms scans = 100 ms simulated
        scan_run::call_ok(&mut c, "step", json!({"cycles": 1}));
    }
    let snap = scan_run::snap(&mut c);
    symbols
        .iter()
        .map(|s| scan_run::i32_at(&snap.pi, s))
        .collect()
}

/// POU-only source + a CONFIGURATION generated from the model compiles
/// through a real compiler and dispatches both tasks at their configured
/// rates.
#[test]
fn test_generated_config_builds_and_dispatches() {
    support::scan_engine_binary();
    support::for_each_compiler(&[], |compiler| {
        let tmp = tempfile::tempdir().unwrap();
        let source = format!("{POUS}\n{}", generate_configuration(&two_rates()).unwrap());
        let src = tmp.path().join("generated.st");
        std::fs::write(&src, source).unwrap();
        let out = tmp.path().join("generated.wasm");
        build_checked(
            compiler,
            &src,
            &out,
            &["--name", "generated", "--version", "0.1.0"],
        );
        assert!(out.exists());

        let counts = counters_after_100_scans(
            &out,
            &["RES0.FAST_INST.COUNTER_FAST", "RES0.SLOW_INST.COUNTER_SLOW"],
        );
        let (fast_count, slow_count) = (counts[0], counts[1]);
        assert!(
            (9..=11).contains(&fast_count),
            "[{}] fast task fired at the wrong rate: {fast_count}",
            compiler.name
        );
        assert!(
            (1..=3).contains(&slow_count),
            "[{}] slow task fired at the wrong rate: {slow_count}",
            compiler.name
        );
    });
}

/// Phase 1 wiring: `--config` reads a wasmplc.json, generates the
/// CONFIGURATION, and produces a running module from a POU-only source.
#[test]
fn test_build_via_config_flag() {
    support::scan_engine_binary();
    support::for_each_compiler(&[], |compiler| {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("main.st"), POUS).unwrap();
        let project = tmp.path().join("wasmplc.json");
        write_project(&project, two_rates());
        let out = tmp.path().join("cfg.wasm");
        build_checked(
            compiler,
            &tmp.path().join("main.st"),
            &out,
            &[
                "--config",
                project.to_str().unwrap(),
                "--name",
                "cfg",
                "--version",
                "0.1.0",
            ],
        );
        let counts = counters_after_100_scans(&out, &["RES0.FAST_INST.COUNTER_FAST"]);
        assert!(
            (9..=11).contains(&counts[0]),
            "[{}] {}",
            compiler.name,
            counts[0]
        );
    });
}

/// Per-task deadlines (wasmplc-runtime-linux/spec/supervision.md §2).
///
/// `--watchdog-us` is one number for a whole device, which cannot serve a
/// 10 ms task beside a 50 ms one: a deadline loose enough for the slow
/// task is no deadline at all for the fast one. Declared per task in
/// wasmplc.json, carried in wasmplc.tasks, and read there by the runtime -
/// so this checks the whole path through a real compiler, not the JSON.
///
/// The join is case-insensitive on purpose: the compilers upper-case task
/// names, so `fast_task` in the project is `FAST_TASK` in the module.
#[test]
fn test_a_task_carries_its_own_watchdog_deadline() {
    support::for_each_compiler(&[], |compiler| {
        let mut model = Value::Object(two_rates());
        model["tasks"][0]["watchdog_us"] = json!(40000); // fast_task declares one
                                                         // slow_task deliberately does not - absent must stay absent, so the
                                                         // runtime falls back to the device's own deadline rather than a zero.
        let Value::Object(model) = model else {
            unreachable!()
        };

        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("main.st"), POUS).unwrap();
        let project = tmp.path().join("wasmplc.json");
        write_project(&project, model);
        let out = tmp.path().join("wd.wasm");
        build_checked(
            compiler,
            &tmp.path().join("main.st"),
            &out,
            &[
                "--config",
                project.to_str().unwrap(),
                "--name",
                "wd",
                "--version",
                "0.1.0",
            ],
        );

        let module = std::fs::read(&out).unwrap();
        let section = read_custom_section(&module, "wasmplc.tasks").unwrap_or_else(|| {
            panic!(
                "[{}] the module has no wasmplc.tasks section",
                compiler.name
            )
        });
        let tasks: Vec<Value> = serde_json::from_slice(section).unwrap();
        let by_name = |name: &str| {
            tasks
                .iter()
                .find(|t| t["name"].as_str().unwrap().to_uppercase() == name)
                .unwrap_or_else(|| panic!("[{}] no task {name}: {tasks:?}", compiler.name))
                .clone()
        };
        assert_eq!(
            by_name("FAST_TASK")["watchdog_us"],
            40000,
            "[{}]",
            compiler.name
        );
        assert!(
            by_name("SLOW_TASK").get("watchdog_us").is_none(),
            "[{}]",
            compiler.name
        );
    });
}

// -- `wasmplc-build configuration`: the generated CONFIGURATION alone ------
//
// What the Workbench's check reads beside the project's files
// (wasmplc-core/spec/abi-revision.md §11, step 6). No compiler is run.

/// `wasmplc-build configuration <flags>` run in `workdir`, with `files`
/// written there first.
fn configuration(workdir: &Path, flags: &[&str], files: &[(&str, &str)]) -> Output {
    for (name, text) in files {
        std::fs::write(workdir.join(name), text).unwrap();
    }
    Command::new(support::build_binary())
        .arg("configuration")
        .args(flags)
        .current_dir(workdir)
        .env("XDG_CACHE_HOME", support::isolated_cache_home())
        .output()
        .expect("wasmplc-build runs")
}

fn two_tasks() -> Value {
    json!({
        "name": "Config0", "resource": "Res0",
        "tasks": [{"name": "fast", "interval_us": 10000, "priority": 0},
                  {"name": "slow", "interval_us": 100000, "priority": 1}],
        "instances": [{"name": "i0", "pou": "main", "task": "fast"},
                      {"name": "i1", "pou": "Supervise", "task": "slow"}],
    })
}

/// The task model's CONFIGURATION, globals.gvl on its own lines after the
/// first - where `globals_lines` says - and the I/O channels on the first,
/// exactly as the build's front puts them.
#[test]
fn test_the_configuration_alone_is_what_a_build_splices_together() {
    let tmp = tempfile::tempdir().unwrap();
    let io_map =
        std::fs::read_to_string(support::toolchain_dir().join("examples/demo_io_map.json"))
            .unwrap();
    let gvl = "VAR_GLOBAL\n    setpoint : INT := 5;\nEND_VAR\n";
    let project = json!({"config": two_tasks()}).to_string();
    let done = configuration(
        tmp.path(),
        &[
            "--config",
            "wasmplc.json",
            "--io-map",
            "io_map.json",
            "--globals",
            "globals.gvl",
            "--py-name",
            "supervise.py",
        ],
        &[
            ("wasmplc.json", &project),
            ("io_map.json", &io_map),
            ("globals.gvl", gvl),
        ],
    );
    assert!(done.status.success(), "{}", support::said(&done));
    let out: Value = serde_json::from_slice(&done.stdout).unwrap();
    let text = out["text"].as_str().unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert!(
        lines[0].starts_with("CONFIGURATION Config0 VAR_GLOBAL pcf8574_20_pin3 AT %IX1.3 : BOOL;"),
        "{}",
        lines[0]
    );
    assert_eq!(out["globals_lines"], json!([2, 3]));
    assert_eq!(lines[1..4], gvl.lines().collect::<Vec<_>>()[..]);
    assert!(text.contains("PROGRAM i0 WITH fast : main;"));
    // The Python task's instance is not IEC's (its file's stem is its POU).
    assert!(!text.contains("Supervise") && !text.contains("i1"));
    let mut first_instance_only = two_tasks();
    first_instance_only["instances"] = json!([two_tasks()["instances"][0]]);
    let expected = generate_configuration(&model(first_instance_only))
        .unwrap()
        .replacen(
            "CONFIGURATION Config0\n",
            &format!("{}\n{gvl}", lines[0]),
            1,
        );
    assert_eq!(text, expected);
}

#[test]
fn test_no_task_model_is_no_configuration() {
    let tmp = tempfile::tempdir().unwrap();
    let done = configuration(tmp.path(), &[], &[]);
    let out: Value = serde_json::from_slice(&done.stdout).unwrap();
    assert_eq!(out, json!({"text": null, "globals_lines": [0, 0]}));
    let project = json!({"platform": null}).to_string();
    let done = configuration(
        tmp.path(),
        &["--config", "wasmplc.json"],
        &[("wasmplc.json", &project)],
    );
    let out: Value = serde_json::from_slice(&done.stdout).unwrap();
    assert!(out["text"].is_null(), "{out}");
}

#[test]
fn test_what_the_front_refuses_the_configuration_refuses() {
    let tmp = tempfile::tempdir().unwrap();
    let project = json!({"config": two_tasks()}).to_string();
    let done = configuration(
        tmp.path(),
        &["--config", "wasmplc.json", "--globals", "globals.gvl"],
        &[
            ("wasmplc.json", &project),
            ("globals.gvl", "VAR_GLOBAL\n    setpoint INT;\nEND_VAR\n"),
        ],
    );
    let stderr = String::from_utf8_lossy(&done.stderr);
    assert!(
        !done.status.success() && stderr.contains("globals.gvl:2"),
        "{stderr}"
    );
}
