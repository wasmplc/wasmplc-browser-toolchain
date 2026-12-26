//! test_py_tasks.py - the Python soft-task front-end (spec/languages.md
//! §4), verified the house way: its pure validation first, then through a
//! real compiler, real mpy-cross, a real wasm-opt pass and a real scan
//! engine - not mocks.
//!
//! The pipeline test's assertions are exact, not approximate: the tick
//! arithmetic (Python rides the IEC program's common tick) makes
//! counter/setpoint/lamp fully deterministic, so a scheduling drift or a
//! stale-read change fails loudly instead of shifting inside a tolerance.
//!
//! The tests of a Python task skip, saying so, without mpy-cross, the
//! generated micropython_embed and wasm-opt (support's `mpy_environment`).

#[path = "support/project_builds.rs"]
mod project_builds;
#[path = "support/scan_run.rs"]
mod scan_run;
mod support;

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use wasmplc_toolchain::py_tasks::{
    check_scan_contract, collect_retain_fields, generate_py_bridge, lint_missing_globals,
    parse_retain_decl, partition_config, BridgeOptions, PyInt, PyTask, PyTasksError, RetainDecl,
    RetainDefault,
};

fn config() -> Value {
    json!({
        "name": "Config0", "resource": "Res0",
        "tasks": [
            {"name": "fast", "interval_us": 10000, "priority": 0},
            {"name": "super", "interval_us": 50000, "priority": 1},
        ],
        "instances": [
            {"name": "main_inst", "pou": "main", "task": "fast"},
            {"name": "super_inst", "pou": "demo_py_super", "task": "super"},
        ],
    })
}

fn spec_message<T: std::fmt::Debug>(r: Result<T, PyTasksError>) -> String {
    match r {
        Err(PyTasksError::Spec(e)) => e.to_string(),
        other => panic!("expected a SpecError, got {other:?}"),
    }
}

fn write(path: &Path, text: &str) -> PathBuf {
    std::fs::write(path, text).unwrap();
    path.to_owned()
}

#[test]
fn test_scan_contract_rejects() {
    let tmp = tempfile::tempdir().unwrap();
    let bad = tmp.path().join("t.py");
    write(&bad, "x = 1\n");
    assert!(spec_message(check_scan_contract(&bad)).contains("no top-level"));
    write(&bad, "def scan(a, b):\n    pass\n");
    assert!(spec_message(check_scan_contract(&bad)).contains("no "));
    write(&bad, "def scan(:\n");
    assert!(spec_message(check_scan_contract(&bad)).contains("syntax error"));
    let ok = write(&tmp.path().join("ok.py"), "def scan(dt=0):\n    pass\n");
    check_scan_contract(&ok).unwrap(); // defaults make it callable bare
}

#[test]
fn test_lint_missing_globals() {
    let tmp = tempfile::tempdir().unwrap();
    let f = tmp.path().join("t.py");
    // The classic: module-level state assigned in scan() without `global`.
    write(
        &f,
        "counter = 0\n\n\ndef scan():\n    counter = counter + 1\n",
    );
    let w = lint_missing_globals(&f).unwrap();
    assert_eq!(w.len(), 1);
    assert!(
        w[0].contains("t.py:5") && w[0].contains("'counter'") && w[0].contains("global counter")
    );

    // Declared global: clean. A genuine local (not module-level): clean.
    write(
        &f,
        "counter = 0\n\n\ndef scan():\n    global counter\n    counter = counter + 1\n    tmp = 1\n    tmp += tmp\n",
    );
    assert!(lint_missing_globals(&f).unwrap().is_empty());

    // A for-loop target shadowing module state is the same trap.
    write(
        &f,
        "i = 0\n\n\ndef scan():\n    for i in range(3):\n        pass\n",
    );
    assert_eq!(lint_missing_globals(&f).unwrap().len(), 1);

    // Syntax errors belong to check_scan_contract, not the lint.
    write(&f, "def scan(:\n");
    assert!(lint_missing_globals(&f).unwrap().is_empty());
}

#[test]
fn test_partition_splits_and_validates() {
    let tmp = tempfile::tempdir().unwrap();
    let py = write(
        &tmp.path().join("demo_py_super.py"),
        "def scan():\n    pass\n",
    );
    let names = |v: &Value, key: &str| -> Vec<String> {
        v[key]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_owned())
            .collect()
    };

    let (iec_model, py_tasks) = partition_config(&config(), std::slice::from_ref(&py)).unwrap();
    // The Python TASK stays declared (the compiler's tick is the one time
    // base, GCD of every interval); only the instance leaves the IEC model.
    assert_eq!(names(&iec_model, "tasks"), ["fast", "super"]);
    assert_eq!(names(&iec_model, "instances"), ["main_inst"]);
    assert_eq!(py_tasks.len(), 1);
    assert_eq!(py_tasks[0].task, "super");
    assert_eq!(py_tasks[0].interval_us, 50000);

    // A Python file nothing schedules is EXCLUDED, not refused - the same
    // standing an uninstantiated ST PROGRAM has, and the state the
    // Workbench draws as "not scheduled".
    let orphan = write(&tmp.path().join("orphan.py"), "def scan():\n    pass\n");
    let (_, with_orphan) = partition_config(&config(), &[py.clone(), orphan]).unwrap();
    let files: Vec<_> = with_orphan
        .iter()
        .map(|t| t.file.file_name().unwrap().to_owned())
        .collect();
    assert_eq!(files, ["demo_py_super.py"]);

    // A task shared between a Python file and an IEC program is refused.
    let mut shared = config();
    shared["instances"]
        .as_array_mut()
        .unwrap()
        .push(json!({"name": "x", "pou": "main", "task": "super"}));
    assert!(
        spec_message(partition_config(&shared, std::slice::from_ref(&py)))
            .contains("schedules both")
    );

    // Python-only is legal: no instances remain, tasks stay declared.
    let mut only_py = config();
    only_py["tasks"] = json!([{"name": "super", "interval_us": 50000, "priority": 1}]);
    only_py["instances"] = json!([{"name": "super_inst", "pou": "demo_py_super", "task": "super"}]);
    let (iec_model, py_tasks) = partition_config(&only_py, std::slice::from_ref(&py)).unwrap();
    assert_eq!(iec_model["instances"], json!([]));
    assert_eq!(names(&iec_model, "tasks"), ["super"]);
    assert_eq!(py_tasks.len(), 1);

    // The generated idle's namespace is reserved.
    let mut stolen = config();
    stolen["instances"] = json!([
        {"name": "WASMPLC_PY_IDLE_INST", "pou": "demo_py_super", "task": "super"},
        {"name": "main_inst", "pou": "main", "task": "fast"}]);
    assert!(spec_message(partition_config(&stolen, &[py])).contains("reserved name"));
}

#[test]
fn test_bridge_divisors_come_from_matiec() {
    let tmp = tempfile::tempdir().unwrap();
    let py = write(&tmp.path().join("s.py"), "def scan():\n    pass\n");
    let tasks = [PyTask {
        task: "super".into(),
        instance: "i".into(),
        interval_us: 15000,
        file: py,
    }];
    // No gating assignment for the task in the compiler's output: refused.
    let none = BTreeMap::new();
    let options = BridgeOptions {
        gate_divisors: &none,
        ..Default::default()
    };
    let r = generate_py_bridge(tmp.path(), &tasks, &[Vec::new()], &[], 5000, 1, &options);
    assert!(spec_message(r).contains("no gating assignment"));
    // Divisor and declared interval must describe the same period.
    let two = BTreeMap::from([("SUPER".to_owned(), 2)]);
    let options = BridgeOptions {
        gate_divisors: &two,
        ..Default::default()
    };
    let r = generate_py_bridge(tmp.path(), &tasks, &[Vec::new()], &[], 5000, 1, &options);
    assert!(spec_message(r).contains("!= declared"));
}

/// The binding is case-insensitive (IEC identifier rules), and both keys'
/// symbol paths uppercase to the same thing - so a case-only collision
/// must fail the build, not shadow silently.
#[test]
fn test_retain_keys_unique_case_insensitively() {
    let tmp = tempfile::tempdir().unwrap();
    let a = write(
        &tmp.path().join("a.py"),
        "RETAIN = {\"total\": \"DINT\", \"TOTAL\": \"DINT\"}\ndef scan():\n    pass\n",
    );
    let tasks = [PyTask {
        task: "t".into(),
        instance: "i".into(),
        interval_us: 10000,
        file: a,
    }];
    assert!(spec_message(collect_retain_fields(&tasks, "Config0", "Res0")).contains("TOTAL"));
}

#[test]
fn test_retain_decl_validation() {
    let tmp = tempfile::tempdir().unwrap();
    let f = tmp.path().join("t.py");
    write(
        &f,
        "RETAIN = {'a': ('DINT', 5), 'b': 'REAL'}\ndef scan():\n    pass\n",
    );
    assert_eq!(
        parse_retain_decl(&f).unwrap(),
        [
            RetainDecl {
                key: "a".into(),
                iec_type: "DINT".into(),
                default: RetainDefault::Int(PyInt::from_i64(5))
            },
            RetainDecl {
                key: "b".into(),
                iec_type: "REAL".into(),
                default: RetainDefault::Float(0.0)
            },
        ]
    );

    write(&f, "RETAIN = {'a': ('NOPE', 1)}\n");
    assert!(spec_message(parse_retain_decl(&f)).contains("unsupported IEC type"));
    write(&f, "RETAIN = {'io': 'DINT'}\n");
    assert!(spec_message(parse_retain_decl(&f)).contains("not a usable identifier"));
    write(&f, "RETAIN = {'a': ('REAL', 'x')}\n");
    assert!(spec_message(parse_retain_decl(&f)).contains("does not"));
    write(&f, "RETAIN = build_it()\n");
    assert!(spec_message(parse_retain_decl(&f)).contains("literal"));
    write(&f, "x = 1\n");
    assert!(parse_retain_decl(&f).unwrap().is_empty());
}

// ---- the pipeline, on a real scan engine -----------------------------------

fn examples() -> PathBuf {
    support::toolchain_dir().join("examples")
}

/// examples/demo_py.st, its project and `py` as its Python task, built to
/// `out` (`_build_demo_py`, and the inline builds that differ from it only
/// in the task file).
fn build_demo_py_with(
    out: &Path,
    py: &Path,
    compiler: &support::Compiler,
    mpy: &[(String, String)],
) {
    let config = examples().join("demo_py.wasmplc.json");
    project_builds::build_st_checked(
        compiler,
        &examples().join("demo_py.st"),
        out,
        &[
            OsStr::new("--config"),
            config.as_os_str(),
            OsStr::new("--py"),
            py.as_os_str(),
        ],
        mpy,
    );
}

fn build_demo_py(out: &Path, compiler: &support::Compiler, mpy: &[(String, String)]) {
    build_demo_py_with(out, &examples().join("demo_py_super.py"), compiler, mpy);
}

/// A test of a Python task on the scan engine, once per installed
/// compiler, skipping where the Python front-end's externals are not set
/// up (the `scan_engine`, `compiler` and `mpy_env` fixtures).
fn for_each_compiler_with_mpy(body: impl Fn(&support::Compiler, &[(String, String)])) {
    support::scan_engine_binary();
    support::for_each_compiler(&[], |compiler| {
        if let Some(mpy) = project_builds::mpy_environment_or_skip(compiler) {
            body(compiler, &mpy);
        }
    });
}

/// The full contract in one deterministic run: the ST task latches and
/// counts at 10 ms, the Python task fires every 50 ms on the program's own
/// tick, reads the PUBLISHED process image (last copy-out - the host-write
/// coexistence model, wasmplc-core/spec/abi.md §2a), writes an M-area
/// setpoint and toggles a Q bit that ST never touches - which must SURVIVE
/// the ST scans in between (diff-based copy-out).
#[test]
fn test_py_task_pipeline() {
    for_each_compiler_with_mpy(|compiler, mpy| {
        let tmp = tempfile::tempdir().unwrap();
        let out = tmp.path().join("demo_py.wasm");
        build_demo_py(&out, compiler, mpy);

        let engine = scan_run::start_engine();
        let mut c = engine.client();
        scan_run::load(&mut c, "A", &out);
        let by_name = scan_run::symbols_by_name(&mut c, "A");
        let (start, lamp) = (&by_name["START"], &by_name["LAMP"]);
        let (counter, setpoint) = (&by_name["COUNTER"], &by_name["SETPOINT"]);

        scan_run::call_ok(&mut c, "activate", json!({"slot": "A", "mode": "cold"}));

        // Python task metadata rides wasmplc.tasks after the IEC tasks' -
        // status reports the ACTIVE slot's section.
        let st = c.call("status", Value::Null);
        assert_eq!(
            support::schedule(st["tasks"].as_array().unwrap()),
            [
                json!({"name": "FAST", "interval_us": 10000, "divisor": 1}),
                json!({"name": "super", "interval_us": 50000, "divisor": 5}),
            ],
            "[{}]",
            compiler.name
        );
        scan_run::call_ok(
            &mut c,
            "write",
            json!({"writes": [scan_run::write_entry(
                scan_run::offset(start) as u64, b"\x01", "pi", scan_run::bit(start))]}),
        );

        // The RETAIN key is an ordinary retain symbol, instance-scoped.
        let total = &by_name["TOTAL"];
        assert_eq!(total["flags"], json!(["retain"]), "[{}]", compiler.name);
        assert_eq!(
            total["path"], "RES0.SUPER_INST.TOTAL",
            "[{}]",
            compiler.name
        );

        // 500 scans at 1 ms = ticks 0..49. counter increments once per
        // tick. Python fires on tick % 5 == 0 (0, 5, ..., 45 - ten times),
        // reading the counter value PUBLISHED by the previous scan's
        // copy-out: at tick 45 that is 45, so setpoint = 90. Ten lamp
        // toggles from FALSE ends FALSE. retain.total starts at its
        // declared cold default (5) and gains 1 per firing: 15.
        scan_run::call_ok(&mut c, "step", json!({"cycles": 500}));
        let snap = scan_run::snap(&mut c);
        assert_eq!(
            scan_run::i32_at(&snap.pi, counter),
            50,
            "[{}] the 10 ms ST task should have ticked 50 times",
            compiler.name
        );
        // 3 x the counter at tick 45: 46 if the ST task's write of that
        // tick is already in the image, 45 if the glue copies the image out
        // at the end of a scan (wasmplc-core/spec/abi.md §2: the glue's).
        let setpoint_v = scan_run::i32_at(&snap.pi, setpoint);
        assert!(
            [90, 92].contains(&setpoint_v),
            "[{}] python read a value other than the counter: {setpoint_v}",
            compiler.name
        );
        assert_eq!(
            scan_run::read_bool(&snap.pi, lamp),
            0,
            "[{}]",
            compiler.name
        );
        assert_eq!(
            scan_run::i32_at(&snap.retain, total),
            15,
            "[{}] retain.total should be cold default 5 + 10 firings",
            compiler.name
        );

        // One more python period: tick 50 reads counter 51 or 50, as above.
        scan_run::call_ok(&mut c, "step", json!({"cycles": 50}));
        let snap = scan_run::snap(&mut c);
        let setpoint_v = scan_run::i32_at(&snap.pi, setpoint);
        assert!(
            [100, 102].contains(&setpoint_v),
            "[{}] {setpoint_v}",
            compiler.name
        );
        assert_eq!(
            scan_run::read_bool(&snap.pi, lamp),
            1,
            "[{}] python's Q bit was clobbered - the diff copy-out coexistence broke",
            compiler.name
        );
    });
}

/// A PYTHON PROGRAM'S HEAP CAN BE SET IN THE BUILT MODULE (py_tasks.rs, the
/// heap's words; wasmplc_modkit::py_heap), as the engineering server sets
/// it to what a controller's pool leaves: the build says its 48 KB, ends
/// the exported `__heap_base` and the memory where the heap ends, and the
/// module set to 24 KB runs the pipeline as built - on the Linux scan
/// engine, whose 16 KB app heap WAMR places at that `__heap_base`, so
/// after the Python heap and not over it.
#[test]
fn test_py_heap_is_set_in_the_module() {
    use wasmplc_modkit::py_heap::{exported_heap_base, py_heap, set_py_heap};
    for_each_compiler_with_mpy(|compiler, mpy| {
        let tmp = tempfile::tempdir().unwrap();
        let built = tmp.path().join("demo_py.wasm");
        build_demo_py(&built, compiler, mpy);
        let module = std::fs::read(&built).unwrap();
        let heap = py_heap(&module).expect("a Python build says where its heap is");
        assert_eq!(heap.bytes, 48 * 1024, "[{}]", compiler.name);
        assert_eq!(heap.start % 16, 0, "[{}]", compiler.name);
        if let Some(end) = exported_heap_base(&module) {
            assert_eq!(end, heap.end(), "[{}]", compiler.name);
        }

        let set = set_py_heap(&module, 24 * 1024).unwrap();
        assert_eq!(py_heap(&set).unwrap().bytes, 24 * 1024);
        let out = tmp.path().join("demo_py_24k.wasm");
        std::fs::write(&out, set).unwrap();

        let engine = scan_run::start_engine();
        let mut c = engine.client();
        scan_run::load(&mut c, "A", &out);
        let by_name = scan_run::symbols_by_name(&mut c, "A");
        let (counter, total) = (&by_name["COUNTER"], &by_name["TOTAL"]);
        scan_run::call_ok(&mut c, "activate", json!({"slot": "A", "mode": "cold"}));
        scan_run::call_ok(&mut c, "step", json!({"cycles": 500}));
        let snap = scan_run::snap(&mut c);
        assert_eq!(scan_run::i32_at(&snap.pi, counter), 50, "[{}]", compiler.name);
        assert_eq!(
            scan_run::i32_at(&snap.retain, total),
            15,
            "[{}] the Python task fires ten times in a 24 KB heap",
            compiler.name
        );
    });
}

/// Python as the PRINCIPAL language: no ST at all, two Python tasks, the
/// fastest at 1 ms. The build injects the reserved idle PROGRAM (the IEC
/// grammar wants one) and the program's tick becomes the GCD of the
/// declared intervals - and the idle must be invisible everywhere: not in
/// wasmplc.tasks, not in symbols.
#[test]
fn test_python_only_project_at_scan_rate() {
    for_each_compiler_with_mpy(|compiler, mpy| {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        std::fs::write(dir.join("project.st"), "").unwrap();
        let fastio = write(
            &dir.join("fastio.py"),
            "RETAIN = {\"n_fast\": \"DINT\"}\n\
             def scan():\n\
             \x20   retain.n_fast = retain.n_fast + 1\n",
        );
        let housekeeping = write(
            &dir.join("housekeeping.py"),
            "RETAIN = {\"n_slow\": \"DINT\"}\n\
             def scan():\n\
             \x20   retain.n_slow = retain.n_slow + 1\n",
        );
        let project = write(
            &dir.join("wasmplc.json"),
            &json!({
                "config": {
                    "name": "Config0", "resource": "Res0",
                    "tasks": [
                        {"name": "fast", "interval_us": 1000, "priority": 0},
                        {"name": "slow", "interval_us": 4000, "priority": 1},
                    ],
                    "instances": [
                        {"name": "fast_inst", "pou": "fastio", "task": "fast"},
                        {"name": "slow_inst", "pou": "housekeeping", "task": "slow"},
                    ],
                }
            })
            .to_string(),
        );
        let out = dir.join("pyonly.wasm");
        project_builds::build_st_checked(
            compiler,
            &dir.join("project.st"),
            &out,
            &[
                OsStr::new("--config"),
                project.as_os_str(),
                OsStr::new("--py"),
                fastio.as_os_str(),
                OsStr::new("--py"),
                housekeeping.as_os_str(),
            ],
            mpy,
        );

        let engine = scan_run::start_engine();
        let mut c = engine.client();
        scan_run::load(&mut c, "A", &out);
        let by_path = scan_run::symbols_by_path(&mut c, "A");
        assert!(
            !by_path.keys().any(|p| p.contains("WASMPLC_PY_IDLE")),
            "[{}] the generated idle leaked into the symbol table",
            compiler.name
        );
        scan_run::call_ok(&mut c, "activate", json!({"slot": "A", "mode": "cold"}));

        // wasmplc.tasks carries ONLY the Python tasks; the tick is the 1 ms
        // GCD, so the divisors are 1 and 4. No idle, no IEC entry.
        let st = c.call("status", Value::Null);
        assert_eq!(
            support::schedule(st["tasks"].as_array().unwrap()),
            [
                json!({"name": "fast", "interval_us": 1000, "divisor": 1}),
                json!({"name": "slow", "interval_us": 4000, "divisor": 4}),
            ],
            "[{}]",
            compiler.name
        );

        // 100 ticks at 1 ms: fast fires every tick (100), slow fires on
        // tick % 4 == 0 (ticks 0..96 - 25 times). Exact, not approximate.
        scan_run::call_ok(&mut c, "step", json!({"cycles": 100}));
        let by_name = scan_run::symbols_by_name(&mut c, "A");
        let snap = scan_run::snap(&mut c);
        assert_eq!(
            scan_run::i32_at(&snap.retain, &by_name["N_FAST"]),
            100,
            "[{}] the 1 ms Python task should fire every tick",
            compiler.name
        );
        assert_eq!(
            scan_run::i32_at(&snap.retain, &by_name["N_SLOW"]),
            25,
            "[{}]",
            compiler.name
        );
    });
}

/// A Python task FASTER than every IEC task: the intervals are GCD'd
/// (10 ms python + 30 ms ST -> 10 ms tick), so python gets divisor 1 and
/// the ST task divisor 3 - the old fastest-IEC-task slow lane is gone.
#[test]
fn test_python_faster_than_iec() {
    for_each_compiler_with_mpy(|compiler, mpy| {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        std::fs::write(
            dir.join("project.st"),
            "PROGRAM main\nVAR\n    n : DINT;\nEND_VAR\nn := n + 1;\nEND_PROGRAM\n",
        )
        .unwrap();
        let quick = write(
            &dir.join("quick.py"),
            "RETAIN = {\"n_py\": \"DINT\"}\n\
             def scan():\n\
             \x20   retain.n_py = retain.n_py + 1\n",
        );
        let project = write(
            &dir.join("wasmplc.json"),
            &json!({
                "config": {
                    "name": "Config0", "resource": "Res0",
                    "tasks": [
                        {"name": "pyfast", "interval_us": 10000, "priority": 0},
                        {"name": "stslow", "interval_us": 30000, "priority": 1},
                    ],
                    "instances": [
                        {"name": "py_inst", "pou": "quick", "task": "pyfast"},
                        {"name": "main_inst", "pou": "main", "task": "stslow"},
                    ],
                }
            })
            .to_string(),
        );
        let out = dir.join("pyfast.wasm");
        project_builds::build_st_checked(
            compiler,
            &dir.join("project.st"),
            &out,
            &[
                OsStr::new("--config"),
                project.as_os_str(),
                OsStr::new("--py"),
                quick.as_os_str(),
            ],
            mpy,
        );

        let engine = scan_run::start_engine();
        let mut c = engine.client();
        scan_run::load(&mut c, "A", &out);
        scan_run::call_ok(&mut c, "activate", json!({"slot": "A", "mode": "cold"}));
        let st = c.call("status", Value::Null);
        assert_eq!(
            support::schedule(st["tasks"].as_array().unwrap()),
            [
                json!({"name": "STSLOW", "interval_us": 30000, "divisor": 3}),
                json!({"name": "pyfast", "interval_us": 10000, "divisor": 1}),
            ],
            "[{}]",
            compiler.name
        );
        let r = scan_run::call_ok(&mut c, "profile", json!({"cycles": 6}));
        let calls = task_calls(&r);
        assert_eq!(
            calls["pyfast"], 6,
            "[{}] python must run every tick",
            compiler.name
        );
        assert_eq!(calls["STSLOW"], 2, "[{}] ticks 0 and 3", compiler.name);
    });
}

/// A `profile` answer's calls, by task name.
fn task_calls(profile: &Value) -> BTreeMap<String, u64> {
    profile["tasks"]
        .as_array()
        .unwrap_or_else(|| panic!("no tasks: {profile}"))
        .iter()
        .map(|t| {
            (
                t["name"].as_str().unwrap().to_owned(),
                t["calls"].as_u64().unwrap(),
            )
        })
        .collect()
}

/// The whole point of the RETAIN key API: the scan engine's path+type
/// migration is language-blind, so a Python key carries its value across an
/// online change and a newly added key arrives at its declared cold default
/// - with zero scan engine changes.
#[test]
fn test_py_retain_migrates_across_online_change() {
    for_each_compiler_with_mpy(|compiler, mpy| {
        let tmp = tempfile::tempdir().unwrap();
        let build = |py_body: &str, out: &Path| {
            let py = write(&tmp.path().join("demo_py_super.py"), py_body);
            build_demo_py_with(out, &py, compiler, mpy);
        };

        let v1 = tmp.path().join("v1.wasm");
        build(
            "RETAIN = {\"total\": (\"DINT\", 5)}\n\
             def scan():\n\
             \x20   retain.total = retain.total + 1\n",
            &v1,
        );
        let v2 = tmp.path().join("v2.wasm");
        build(
            "RETAIN = {\"total\": (\"DINT\", 5), \"high_water\": (\"REAL\", 1.5)}\n\
             def scan():\n\
             \x20   retain.total = retain.total + 1\n",
            &v2,
        );

        let engine = scan_run::start_engine();
        let mut c = engine.client();
        scan_run::load(&mut c, "A", &v1);
        scan_run::call_ok(&mut c, "activate", json!({"slot": "A", "mode": "cold"}));
        scan_run::call_ok(&mut c, "step", json!({"cycles": 500})); // 10 firings: total = 15

        scan_run::load(&mut c, "B", &v2);
        let r = scan_run::call_ok(&mut c, "activate", json!({"slot": "B", "mode": "online"}));
        let listed = |key: &str, path: &str| {
            r["retain"][key]
                .as_array()
                .is_some_and(|paths| paths.contains(&json!(path)))
        };
        assert!(
            listed("carried", "RES0.SUPER_INST.TOTAL"),
            "[{}] {r}",
            compiler.name
        );
        assert!(
            listed("added", "RES0.SUPER_INST.HIGH_WATER"),
            "[{}] {r}",
            compiler.name
        );

        let by_name = scan_run::symbols_by_name(&mut c, "B");
        let snap = scan_run::snap(&mut c);
        assert_eq!(
            scan_run::i32_at(&snap.retain, &by_name["TOTAL"]),
            15,
            "[{}] retain.total did not carry across the online change",
            compiler.name
        );
        assert_eq!(
            scan_run::f32_at(&snap.retain, &by_name["HIGH_WATER"]),
            1.5,
            "[{}] the added key should arrive at its declared cold default",
            compiler.name
        );

        // And the carried value keeps counting in the new program.
        scan_run::call_ok(&mut c, "step", json!({"cycles": 50}));
        let snap = scan_run::snap(&mut c);
        assert_eq!(
            scan_run::i32_at(&snap.retain, &by_name["TOTAL"]),
            16,
            "[{}]",
            compiler.name
        );
    });
}

/// `profile` dispatches by divisor through task_run - the Python task must
/// be callable there like any IEC task (wasmplc-core/spec/abi.md §3).
#[test]
fn test_py_profile_times_the_python_task() {
    for_each_compiler_with_mpy(|compiler, mpy| {
        let tmp = tempfile::tempdir().unwrap();
        let out = tmp.path().join("demo_py.wasm");
        build_demo_py(&out, compiler, mpy);
        let engine = scan_run::start_engine();
        let mut c = engine.client();
        scan_run::load(&mut c, "A", &out);
        scan_run::call_ok(&mut c, "activate", json!({"slot": "A", "mode": "cold"}));
        let r = scan_run::call_ok(&mut c, "profile", json!({"cycles": 10}));
        let calls = task_calls(&r);
        assert_eq!(calls["super"], 2, "[{}] ticks 0 and 5", compiler.name);
        assert_eq!(calls["FAST"], 10, "[{}]", compiler.name);
    });
}

/// An uncaught exception FAULTs the program (trap at scan end, after the
/// state is published) and stop+reset recovers it - the same contract a
/// divide-by-zero in ST has.
#[test]
fn test_uncaught_python_exception_is_a_recoverable_fault() {
    for_each_compiler_with_mpy(|compiler, mpy| {
        let tmp = tempfile::tempdir().unwrap();
        let bad = write(
            &tmp.path().join("demo_py_super.py"),
            "def scan():\n    raise RuntimeError('supervisory logic bug')\n",
        );
        let out = tmp.path().join("bad.wasm");
        build_demo_py_with(&out, &bad, compiler, mpy);

        let engine = scan_run::start_engine();
        let mut c = engine.client();
        scan_run::load(&mut c, "A", &out);
        scan_run::call_ok(&mut c, "activate", json!({"slot": "A", "mode": "cold"}));
        scan_run::call_ok(&mut c, "run", Value::Null);
        let deadline = Instant::now() + Duration::from_secs(5);
        let st = loop {
            let st = c.call("status", Value::Null);
            if st["state"] == "FAULT" || Instant::now() > deadline {
                break st;
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        assert_eq!(
            st["state"], "FAULT",
            "[{}] uncaught python exception never faulted",
            compiler.name
        );
        // The exception line - not a bare 'unreachable' - is the fault
        // reason the status bar and run-refusals repeat, and the full
        // traceback (file AND line) is in the device log under source
        // 'program'.
        assert_eq!(
            st["fault_reason"], "RuntimeError: supervisory logic bug",
            "[{}]",
            compiler.name
        );
        let log = c.call("log", json!({"since": 0}));
        let py_lines: Vec<&str> = log["entries"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["source"] == "program")
            .map(|e| e["text"].as_str().unwrap())
            .collect();
        assert!(
            py_lines.iter().any(|l| l.contains("Traceback")),
            "[{}] {py_lines:?}",
            compiler.name
        );
        assert!(
            py_lines
                .iter()
                .any(|l| l.contains("File \"demo_py_super.py\", line 2, in scan")),
            "[{}] {py_lines:?}",
            compiler.name
        );
        scan_run::call_ok(&mut c, "stop", Value::Null);
        scan_run::call_ok(&mut c, "reset", json!({"mode": "warm"}));
    });
}

/// A project without Python tasks must not acquire the VM, the wasm-opt
/// pass, or the wasi toolchain - its build stays what it always was
/// (verified byte-identical against the pre-Python toolchain when this
/// landed; this guards the observable half of that).
#[test]
fn test_st_only_build_carries_no_python_machinery() {
    support::for_each_compiler(&[], |compiler| {
        let tmp = tempfile::tempdir().unwrap();
        let out = tmp.path().join("mt.wasm");
        project_builds::build_st_checked(
            compiler,
            &examples().join("demo_multitask.st"),
            &out,
            &[],
            &[],
        );
        let data = std::fs::read(&out).unwrap();
        // wasmplc_drive: the bridge's way into Python.
        assert!(
            !scan_run::contains_bytes(&data, b"wasmplc_drive"),
            "[{}]",
            compiler.name
        );
        // the VM alone is ~200 KB
        assert!(data.len() < 100_000, "[{}] {}", compiler.name, data.len());
    });
}

// ---- module globals, read from a RUNNING program ---------------------------

/// A one-task Python program whose module globals are the point.
fn build_py_globals(
    out: &Path,
    compiler: &support::Compiler,
    mpy: &[(String, String)],
    dir: &Path,
    body: &str,
) {
    let py = write(&dir.join("globals_task.py"), body);
    let cfg = write(
        &dir.join("wasmplc.json"),
        &json!({
            "schema": "wasmplc.project/v0",
            "config": globals_task_config(),
        })
        .to_string(),
    );
    project_builds::build_st_checked(
        compiler,
        &examples().join("demo_py.st"),
        out,
        &[
            OsStr::new("--config"),
            cfg.as_os_str(),
            OsStr::new("--py"),
            py.as_os_str(),
        ],
        mpy,
    );
}

/// demo_py.st's `main` at 10 ms beside globals_task.py at 50 ms.
fn globals_task_config() -> Value {
    json!({
        "name": "Config0", "resource": "Res0",
        "tasks": [
            {"name": "fast", "interval_us": 10000, "priority": 0},
            {"name": "super", "interval_us": 50000, "priority": 1},
        ],
        "instances": [
            {"name": "main_inst", "pou": "main", "task": "fast"},
            {"name": "super_inst", "pou": "globals_task", "task": "super"},
        ],
    })
}

/// The device's live view of Python's OWN state (spec/languages.md §4).
/// io./retain. references are symbols and ride the watch path; a plain
/// module global has no address and no type, so this op is the only way a
/// device can see one at all - and it must track a program that is
/// actually advancing, not return a snapshot frozen at load.
#[test]
fn test_py_globals_reads_a_running_program() {
    for_each_compiler_with_mpy(|compiler, mpy| {
        let tmp = tempfile::tempdir().unwrap();
        let out = tmp.path().join("g.wasm");
        build_py_globals(
            &out,
            compiler,
            mpy,
            tmp.path(),
            "ticks = 0\nname = 'idle'\n\n\
             def scan():\n\
             \x20   global ticks, name\n\
             \x20   ticks = ticks + 1\n\
             \x20   name = 'running'\n",
        );
        let engine = scan_run::start_engine();
        let mut c = engine.client();
        scan_run::load(&mut c, "A", &out);

        // Before activation there is no program to ask about.
        let r = c.call("py_globals", Value::Null);
        assert!(
            !scan_run::ok(&r) && r["error"]["code"] == "STATE_CONFLICT",
            "[{}] {r}",
            compiler.name
        );

        scan_run::call_ok(&mut c, "activate", json!({"slot": "A", "mode": "cold"}));
        let r = scan_run::call_ok(&mut c, "py_globals", Value::Null);
        assert_eq!(r["truncated"], false, "[{}] {r}", compiler.name);
        assert!(r["held_us"].is_number(), "[{}] {r}", compiler.name);
        let parsed = project_builds::parse_py_globals(r["globals"].as_str().unwrap());
        let task = &parsed["globals_task.py"];
        assert_eq!(task["ticks"], "0", "[{}]", compiler.name);
        assert_eq!(
            task["name"], "'idle'",
            "[{}] reprs, not str()",
            compiler.name
        );

        // Advance the program: the listing must follow it.
        scan_run::call_ok(&mut c, "step", json!({"cycles": 250}));
        let r = c.call("py_globals", Value::Null);
        let parsed = project_builds::parse_py_globals(r["globals"].as_str().unwrap());
        let task = &parsed["globals_task.py"];
        assert_eq!(
            task["ticks"], "5",
            "[{}] globals froze at load",
            compiler.name
        );
        assert_eq!(task["name"], "'running'", "[{}]", compiler.name);

        // The binding objects are enumerated but are not program state - a
        // client filters them by their <...> repr rather than by name.
        assert!(task["io"].starts_with('<'), "[{}] {task:?}", compiler.name);
    });
}

/// A value bigger than the module's 4 kB listing buffer must not cost an
/// unbounded read, and must not produce a HALF-PRINTED repr badged as a
/// value: the enumeration stops, the incomplete final line is dropped, and
/// the client is told the listing is short.
#[test]
fn test_py_globals_truncation_drops_the_partial_line() {
    for_each_compiler_with_mpy(|compiler, mpy| {
        let tmp = tempfile::tempdir().unwrap();
        let out = tmp.path().join("big.wasm");
        build_py_globals(
            &out,
            compiler,
            mpy,
            tmp.path(),
            "small = 1\nbig = [7] * 4000\n\n\
             def scan():\n\
             \x20   global small\n\
             \x20   small = small + 1\n",
        );
        let engine = scan_run::start_engine();
        let mut c = engine.client();
        scan_run::load(&mut c, "A", &out);
        scan_run::call_ok(&mut c, "activate", json!({"slot": "A", "mode": "cold"}));

        let r = scan_run::call_ok(&mut c, "py_globals", Value::Null);
        assert_eq!(
            r["truncated"], true,
            "[{}] a 4000-element list should overrun the buffer",
            compiler.name
        );
        // Every line that survived is COMPLETE: the partial repr is gone,
        // so nothing can be badged with a value the program never held.
        let listing = r["globals"].as_str().unwrap();
        for line in listing.lines() {
            assert!(
                line.contains(':') && line.contains('='),
                "[{}] partial line survived: {line:?}",
                compiler.name
            );
        }
        let parsed = project_builds::parse_py_globals(listing);
        assert!(
            !parsed
                .get("globals_task.py")
                .is_some_and(|names| names.contains_key("big")),
            "[{}] the oversized value must not appear half-printed",
            compiler.name
        );
        // The read still terminates promptly - this is the bound the
        // polling cadence depends on.
        assert!(
            r["held_us"].as_f64().unwrap() < 50_000.0,
            "[{}] {}",
            compiler.name,
            r["held_us"]
        );
    });
}

/// An unscheduled .py must not break the project's build.
///
/// Writing a task file and scheduling it are two steps, and the Workbench
/// shows the gap between them as a "not scheduled" chip - so the build has
/// to survive it. The file is left OUT of the artifact (no task, and its
/// contents cannot fault a program it is not in), and named in a warning,
/// because the other way to get here is a typo in the instance's `pou`.
#[test]
fn test_unscheduled_py_file_builds_and_warns() {
    for_each_compiler_with_mpy(|compiler, mpy| {
        let tmp = tempfile::tempdir().unwrap();
        let out = tmp.path().join("u.wasm");
        let scheduled = write(
            &tmp.path().join("globals_task.py"),
            "def scan():\n    pass\n",
        );
        // Deliberately not even a valid task body: an excluded file has no
        // say in whether this program builds. Still true now that a `.py`
        // without scan() is a LIBRARY (spec/libraries.md §4b) - a file
        // nothing imports is claimed by nobody, so its syntax error stays
        // its own business.
        let orphan = write(&tmp.path().join("orphan.py"), "this is not python at all\n");
        let cfg = write(
            &tmp.path().join("wasmplc.json"),
            &json!({"config": globals_task_config()}).to_string(),
        );
        let done = project_builds::build_st(
            compiler,
            &examples().join("demo_py.st"),
            &out,
            &[
                OsStr::new("--config"),
                cfg.as_os_str(),
                OsStr::new("--py"),
                scheduled.as_os_str(),
                OsStr::new("--py"),
                orphan.as_os_str(),
            ],
            mpy,
        );
        assert!(
            done.status.success(),
            "[{}] {}",
            compiler.name,
            support::said(&done)
        );
        let stderr = project_builds::stderr(&done);
        assert!(
            stderr.contains("orphan.py is not valid Python"),
            "[{}] {stderr}",
            compiler.name
        );
        assert!(
            stderr.contains("nothing imports it"),
            "[{}] {stderr}",
            compiler.name
        );
        assert!(
            stderr.contains("not part of this program"),
            "[{}] {stderr}",
            compiler.name
        );

        // And the artifact really carries ONE python task, not two.
        let engine = scan_run::start_engine();
        let mut c = engine.client();
        scan_run::load(&mut c, "A", &out);
        scan_run::call_ok(&mut c, "activate", json!({"slot": "A", "mode": "cold"}));
        let tasks = c.call("status", Value::Null)["tasks"].clone();
        let names: Vec<&str> = tasks
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["FAST", "super"], "[{}] {tasks}", compiler.name);
    });
}
