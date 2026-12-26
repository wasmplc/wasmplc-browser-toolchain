//! test_py_libraries.py - Python LIBRARY files (spec/libraries.md §4b): a
//! `.py` with no top-level `scan()` is not a broken task, it is a module
//! the task files import.
//!
//! The discriminator and the contract first, no externals needed; then
//! verified the house way - real mpy-cross, a real wasm-opt pass, a real
//! compiler and a real scan engine - because the claim is a RUNTIME one:
//! `import scale` has to resolve inside a wasm module with no filesystem,
//! which it only does if the build registered the module in `sys.modules`
//! before any task body ran. A mocked import proves nothing about that.
//! Those skip, saying so, without the Python front-end's externals
//! (support's `mpy_environment`).

#[path = "support/project_builds.rs"]
mod project_builds;
#[path = "support/scan_run.rs"]
mod scan_run;
mod support;

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Output;
use std::time::Duration;

use serde_json::{json, Value};

use wasmplc_toolchain::py_tasks::{
    check_imports, check_library_contract, declares_scan, imported_modules, imports_with_lines,
    order_libraries, vm_modules, PyTasksError,
};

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

fn set(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|s| s.to_string()).collect()
}

/// The one rule (spec/libraries.md §1): the file's own content says which
/// it is - no metadata, no naming convention, no registry.
#[test]
fn test_scan_decides_task_or_library() {
    let tmp = tempfile::tempdir().unwrap();
    let task = write(&tmp.path().join("worker.py"), "def scan():\n    pass\n");
    let lib = write(
        &tmp.path().join("scale.py"),
        "GAIN = 3\n\n\ndef scaled(raw):\n    return raw * GAIN\n",
    );
    assert!(declares_scan(&task).unwrap() && !declares_scan(&lib).unwrap());

    // An indented scan() is a method, not the task body the runtime calls.
    let nested = write(
        &tmp.path().join("thing.py"),
        "class Thing:\n    def scan(self):\n        pass\n",
    );
    assert!(!declares_scan(&nested).unwrap());

    // A file that does not PARSE is neither: reporting it as a library
    // would turn a typo into a task that silently never runs.
    let broken = write(&tmp.path().join("oops.py"), "def scan(:\n");
    assert!(spec_message(declares_scan(&broken)).contains("syntax error"));
}

/// D1/D2, decided: `io` is the DEVICE's process image and a library that
/// scales a sensor is the natural case; `retain` is instance-scoped and a
/// library has no instance, so it cannot exist here.
#[test]
fn test_a_library_may_touch_io_but_not_retain() {
    let tmp = tempfile::tempdir().unwrap();
    let ok = write(
        &tmp.path().join("scale.py"),
        "def blink():\n    io.LAMP = not io.lamp\n",
    );
    check_library_contract(&ok).unwrap(); // io is fine

    let declared = write(
        &tmp.path().join("bad_retain.py"),
        "RETAIN = {'total': ('DINT', 0)}\n",
    );
    assert!(spec_message(check_library_contract(&declared)).contains("cannot declare RETAIN"));

    let used = write(
        &tmp.path().join("bad_use.py"),
        "def bump():\n    retain.total = retain.total + 1\n",
    );
    assert!(spec_message(check_library_contract(&used))
        .contains("`retain` is not defined in a library"));

    // A file's OWN `retain` is the user's business, not this rule's.
    let shadow = write(
        &tmp.path().join("shadow.py"),
        "def keep(retain):\n    return retain\n",
    );
    check_library_contract(&shadow).unwrap();
}

/// A module must be in sys.modules before another module's body imports
/// it, and there is no filesystem to fall back on. So the order is
/// computed here, and a cycle is a build error naming both files.
#[test]
fn test_import_order_is_decided_at_build_time() {
    let tmp = tempfile::tempdir().unwrap();
    let a = write(
        &tmp.path().join("a.py"),
        "import b\n\n\ndef f():\n    return b.g()\n",
    );
    let b = write(&tmp.path().join("b.py"), "from c import h\n");
    let c = write(&tmp.path().join("c.py"), "def h():\n    return 1\n");
    let names = |v: Vec<PathBuf>| -> Vec<String> {
        v.iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect()
    };
    assert_eq!(
        names(order_libraries(&[a.clone(), b.clone(), c.clone()]).unwrap()),
        ["c.py", "b.py", "a.py"]
    );

    // An import that names no project library orders nothing.
    let d = write(&tmp.path().join("d.py"), "import math\nimport c\n");
    assert_eq!(names(order_libraries(&[d, c]).unwrap()), ["c.py", "d.py"]);

    write(&b, "import a\n");
    assert!(spec_message(order_libraries(&[a, b])).contains("circular import"));
}

/// A project is a flat set of files, not a package - `from . import x`
/// has nothing to mean, and would fail at activation.
#[test]
fn test_a_relative_import_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let f = write(&tmp.path().join("lib.py"), "from . import helper\n");
    assert!(spec_message(imported_modules(&f)).contains("relative import"));
}

/// What `import` can find besides the project's own files is a CONFIG of
/// the MicroPython build, so it is read out of the embed tree the build
/// actually compiles.
#[test]
fn test_the_runtime_module_list_is_read_not_guessed() {
    let tmp = tempfile::tempdir().unwrap();
    let genhdr = tmp.path().join("genhdr");
    std::fs::create_dir(&genhdr).unwrap();
    write(
        &genhdr.join("moduledefs.h"),
        "extern const struct _mp_obj_module_t mp_module_gc;\n\
         #define MODULE_DEF_GC { MP_ROM_QSTR(MP_QSTR_gc), MP_ROM_PTR(&mp_module_gc) },\n\
         #define MODULE_DEF_SYS { MP_ROM_QSTR(MP_QSTR_sys), MP_ROM_PTR(&mp_module_sys) },\n",
    );
    assert_eq!(vm_modules(tmp.path()), Some(set(&["gc", "sys"])));
    // No header: the caller skips the check rather than refusing imports
    // it cannot judge.
    assert_eq!(vm_modules(&tmp.path().join("nowhere")), None);
}

/// The failure this replaces is the worst kind: an unresolvable import
/// raises ImportError at VM INIT, so it faults the first scan of a program
/// that was already deployed and activated.
#[test]
fn test_an_import_of_nothing_is_refused_with_its_line() {
    let tmp = tempfile::tempdir().unwrap();
    let task = write(
        &tmp.path().join("worker.py"),
        "import scale\nimport math\n\n\ndef scan():\n    pass\n",
    );
    let lib = write(
        &tmp.path().join("scale.py"),
        "def scaled(x):\n    return x\n",
    );

    assert_eq!(
        imports_with_lines(&task).unwrap(),
        [("scale".to_owned(), 1), ("math".to_owned(), 2)]
    );
    check_imports(
        std::slice::from_ref(&lib),
        &set(&["scale"]),
        &set(&["builtins", "gc"]),
    )
    .unwrap();

    let message = spec_message(check_imports(
        &[task.clone(), lib],
        &set(&["scale"]),
        &set(&["builtins", "gc"]),
    ));
    assert!(message.contains("worker.py:2"));
    assert!(message.contains("no module 'math'"));
    // It says what IS importable, in both directions.
    assert!(message.contains("scale") && message.contains("gc"));

    // A module the VM really has is fine, whatever this project declares.
    write(&task, "import gc\n\n\ndef scan():\n    pass\n");
    check_imports(&[task], &BTreeSet::new(), &set(&["builtins", "gc"])).unwrap();
}

// ---- the real thing: built and run -----------------------------------------

const LIBRARY: &str = "\
# A library file: no scan(), so nothing schedules it. `io` is here - it
# is the device's process image, not one task's (spec/libraries.md D1).
GAIN = 3
calls = 0


def scaled(raw):
    global calls
    calls = calls + 1
    return raw * GAIN


def blink():
    io.LAMP = not io.lamp
";

const TASK: &str = "\
import scale

RETAIN = {\"total\": (\"DINT\", 0)}


def scan():
    io.setpoint = scale.scaled(io.COUNTER)
    scale.blink()
    retain.total = retain.total + 1
";

const MAIN_ST: &str = "\
PROGRAM main
VAR
    start AT %IX0.0 : BOOL;
    lamp AT %QX0.2 : BOOL;
    counter AT %QD4 : DINT;
    setpoint AT %MD0 : DINT;
END_VAR

counter := counter + 1;

END_PROGRAM
";

fn config() -> Value {
    json!({
        "schema": "wasmplc.project/v0",
        "config": {
            "name": "Config0", "resource": "Res0",
            "tasks": [
                {"name": "fast", "interval_us": 10000, "priority": 0},
                {"name": "slow", "interval_us": 50000, "priority": 1},
            ],
            "instances": [
                {"name": "main_inst", "pou": "main", "task": "fast"},
                {"name": "worker_inst", "pou": "worker", "task": "slow"},
            ],
        },
    })
}

/// main.st, wasmplc.json and `py_files` (in that order) in `dir`, built to
/// `out` - exactly as the engineering server builds a project.
fn build_project(
    dir: &Path,
    out: &Path,
    py_files: &[&str],
    compiler: &support::Compiler,
    mpy: &[(String, String)],
) -> Output {
    let project = dir.join("wasmplc.json");
    let py_paths: Vec<PathBuf> = py_files.iter().map(|name| dir.join(name)).collect();
    let mut rest: Vec<&OsStr> = vec![OsStr::new("--config"), project.as_os_str()];
    for py in &py_paths {
        rest.extend([OsStr::new("--py"), py.as_os_str()]);
    }
    project_builds::build_st(compiler, &dir.join("main.st"), out, &rest, mpy)
}

/// A two-file Python program - one task, one library it imports - plus an
/// ST program, built exactly as the engineering server builds one
/// (`_build`).
fn build_with(
    dir: &Path,
    compiler: &support::Compiler,
    mpy: &[(String, String)],
    library: &str,
    task: &str,
) -> (PathBuf, Output) {
    write(&dir.join("scale.py"), library);
    write(&dir.join("worker.py"), task);
    write(&dir.join("main.st"), MAIN_ST);
    write(&dir.join("wasmplc.json"), &config().to_string());
    let out = dir.join("lib.wasm");
    let done = build_project(dir, &out, &["worker.py", "scale.py"], compiler, mpy);
    (out, done)
}

fn build(dir: &Path, compiler: &support::Compiler, mpy: &[(String, String)]) -> (PathBuf, Output) {
    build_with(dir, compiler, mpy, LIBRARY, TASK)
}

/// LIBRARY, raising at its import.
fn library_that_raises() -> String {
    format!("{LIBRARY}\n\nraise ValueError(\"library boom\")\n")
}

/// A test of a built Python program, once per installed compiler,
/// skipping where the Python front-end's externals are not set up (the
/// `compiler` and `mpy_env` fixtures).
fn for_each_compiler_with_mpy(body: impl Fn(&support::Compiler, &[(String, String)])) {
    support::for_each_compiler(&[], |compiler| {
        if let Some(mpy) = project_builds::mpy_environment_or_skip(compiler) {
            body(compiler, &mpy);
        }
    });
}

/// [`for_each_compiler_with_mpy`] for a test that also runs the scan
/// engine (the `scan_engine` fixture first).
fn for_each_compiler_with_mpy_and_engine(body: impl Fn(&support::Compiler, &[(String, String)])) {
    support::scan_engine_binary();
    for_each_compiler_with_mpy(body);
}

fn assert_built(compiler: &support::Compiler, done: &Output) {
    assert!(
        done.status.success(),
        "[{}] {}",
        compiler.name,
        support::said(done)
    );
}

/// The whole point, end to end: `import scale` resolves inside the wasm
/// module, the library's function runs on the scan, and the library writes
/// the process image through its own `io`.
#[test]
fn test_a_task_imports_a_library_on_a_real_device() {
    for_each_compiler_with_mpy_and_engine(|compiler, mpy| {
        let tmp = tempfile::tempdir().unwrap();
        let (out, done) = build(tmp.path(), compiler, mpy);
        assert_built(compiler, &done);
        // A library is BUILT and not scheduled - the "not part of this
        // program" warning is for a TASK nobody runs, and must not fire here.
        let stderr = project_builds::stderr(&done);
        assert!(!stderr.contains("scale.py"), "[{}] {stderr}", compiler.name);

        let engine = scan_run::start_engine();
        let mut c = engine.client();
        scan_run::load(&mut c, "A", &out);
        let by_name = scan_run::symbols_by_name(&mut c, "A");
        scan_run::call_ok(&mut c, "activate", json!({"slot": "A", "mode": "cold"}));

        // 250 cycles at 1 ms = ticks 0..24. The ST task counts once per
        // tick; the Python task fires on tick % 5 == 0 (0, 5, 10, 15, 20 -
        // five times), reading the counter.
        scan_run::call_ok(&mut c, "step", json!({"cycles": 250}));
        let snap = scan_run::snap(&mut c);
        let counter_v = scan_run::i32_at(&snap.pi, &by_name["COUNTER"]);
        let setpoint_v = scan_run::i32_at(&snap.pi, &by_name["SETPOINT"]);
        let runs = scan_run::i32_at(&snap.retain, &by_name["TOTAL"]);
        let lamp_v = scan_run::read_bool(&snap.pi, &by_name["LAMP"]);

        assert_eq!(counter_v, 25, "[{}]", compiler.name);
        assert_eq!(
            runs, 5,
            "[{}] the 50 ms Python task should have fired five times",
            compiler.name
        );
        // The library's function computed this: GAIN(3) x the counter it
        // was handed on the last firing, at tick 20 - 21 if the ST task's
        // write of that tick is already in the image, 20 if the glue copies
        // the image out at the end of a scan (wasmplc-core/spec/abi.md §2:
        // the glue's).
        assert!(
            [60, 63].contains(&setpoint_v),
            "[{}] {setpoint_v}",
            compiler.name
        );
        // ... and the library WROTE an output itself, through its own `io`
        // (D1). Five toggles from FALSE ends TRUE.
        assert_eq!(
            lamp_v, 1,
            "[{}] the library's io write never reached the process image",
            compiler.name
        );

        // The library's OWN module state is program state, and the
        // device's live view lists it under the library's file name -
        // otherwise its editor would show no live values at all.
        let listing = scan_run::call_ok(&mut c, "py_globals", Value::Null);
        let by_file = project_builds::parse_py_globals(listing["globals"].as_str().unwrap());
        assert_eq!(by_file["scale.py"]["GAIN"], "3", "[{}]", compiler.name);
        assert_eq!(
            by_file["scale.py"]["calls"],
            runs.to_string(),
            "[{}] {:?}",
            compiler.name,
            by_file["scale.py"]
        );
        assert!(
            by_file["worker.py"]["scale"].starts_with("<module"),
            "[{}] {:?}",
            compiler.name,
            by_file["worker.py"]
        );
    });
}

/// D3: a library body runs at VM init, which is INSIDE activate. A failure
/// there is a FAULT, as a hang there is (florin, 2026-10-26: "a crash or a
/// hang in init should be handled both like a FAULT"): the program is
/// active, in FAULT, and the reason is the traceback's last line. It used
/// to be refused with nothing swapped in.
#[test]
fn test_a_library_that_raises_at_import_faults_the_activation() {
    for_each_compiler_with_mpy_and_engine(|compiler, mpy| {
        let tmp = tempfile::tempdir().unwrap();
        let (out, done) = build_with(tmp.path(), compiler, mpy, &library_that_raises(), TASK);
        assert_built(compiler, &done);

        let engine = scan_run::start_engine();
        let mut c = engine.client();
        scan_run::load(&mut c, "A", &out);
        let r = scan_run::call_ok(&mut c, "activate", json!({"slot": "A", "mode": "cold"}));
        let fault = r["fault"].as_str().unwrap_or_default();
        assert!(
            fault.starts_with("init of slot A trapped:"),
            "[{}] {r}",
            compiler.name
        );
        assert!(fault.contains("library boom"), "[{}] {r}", compiler.name);
        let st = c.call("status", Value::Null);
        assert!(
            st["state"] == "FAULT" && st["active_slot"] == "A",
            "[{}] {st}",
            compiler.name
        );
        assert!(
            st["fault_reason"]
                .as_str()
                .is_some_and(|why| why.contains("library boom")),
            "[{}] {st}",
            compiler.name
        );
        assert_eq!(st["awaiting_init"], true, "[{}] {st}", compiler.name);

        // The traceback names the file and the line, in the device log, on
        // the same surface a scan-time fault uses.
        let log = c.call("log", Value::Null);
        let text: Vec<&str> = log["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["text"].as_str().unwrap())
            .collect();
        let text = text.join("\n");
        assert!(
            text.contains("scale.py") && text.contains("line"),
            "[{}] {text}",
            compiler.name
        );

        // RUN is the acknowledgement: init again, which raises again -
        // still FAULT, and the run is refused with why.
        let r = c.call("run", Value::Null);
        assert!(
            !scan_run::ok(&r)
                && r["error"]["message"]
                    .as_str()
                    .is_some_and(|m| m.contains("library boom")),
            "[{}] {r}",
            compiler.name
        );
        assert_eq!(
            c.call("status", Value::Null)["state"],
            "FAULT",
            "[{}]",
            compiler.name
        );
    });
}

/// Online too (florin, 2026-10-26): what was running stops and the new
/// program is in FAULT - the same outcome as an init that hangs, where the
/// engine has to end. It used to be refused with the old program left
/// running.
#[test]
fn test_an_online_change_whose_init_crashes_faults_like_a_hang_would() {
    for_each_compiler_with_mpy_and_engine(|compiler, mpy| {
        let tmp = tempfile::tempdir().unwrap();
        let (good, done) = build(tmp.path(), compiler, mpy);
        assert_built(compiler, &done);
        let broken_dir = tmp.path().join("broken");
        std::fs::create_dir(&broken_dir).unwrap();
        let (bad, done) = build_with(&broken_dir, compiler, mpy, &library_that_raises(), TASK);
        assert_built(compiler, &done);

        let engine = scan_run::start_engine();
        let mut c = engine.client();
        scan_run::load(&mut c, "A", &good);
        scan_run::call_ok(&mut c, "activate", json!({"slot": "A", "mode": "cold"}));
        scan_run::call_ok(&mut c, "run", Value::Null);
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(
            c.call("status", Value::Null)["state"],
            "RUN",
            "[{}]",
            compiler.name
        );

        scan_run::load(&mut c, "B", &bad);
        let r = c.call("activate", json!({"slot": "B", "mode": "online"}));
        assert!(
            scan_run::ok(&r)
                && r["fault"]
                    .as_str()
                    .is_some_and(|f| f.contains("library boom")),
            "[{}] {r}",
            compiler.name
        );

        let after = c.call("status", Value::Null);
        assert!(
            after["state"] == "FAULT" && after["active_slot"] == "B",
            "[{}] {after}",
            compiler.name
        );
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(
            c.call("status", Value::Null)["scan_count"],
            after["scan_count"],
            "[{}] a faulted program scanned",
            compiler.name
        );

        // Deploying the good one again is the way back.
        scan_run::call_ok(&mut c, "stop", Value::Null);
        scan_run::call_ok(&mut c, "activate", json!({"slot": "A", "mode": "cold"}));
        assert!(
            c.call("status", Value::Null)["fault_reason"].is_null(),
            "[{}]",
            compiler.name
        );
    });
}

/// The other half of §1: a file that HAS a scan() and no instance is a
/// task nobody runs - a typo in an instance's pou looks exactly like this,
/// so it keeps its warning and stays out of the build.
#[test]
fn test_a_task_file_nobody_schedules_is_still_excluded_and_warned() {
    for_each_compiler_with_mpy(|compiler, mpy| {
        let tmp = tempfile::tempdir().unwrap();
        let (_, done) = build(tmp.path(), compiler, mpy);
        assert_built(compiler, &done);
        write(&tmp.path().join("lonely.py"), "def scan():\n    pass\n");
        let done = build_project(
            tmp.path(),
            &tmp.path().join("b.wasm"),
            &["worker.py", "scale.py", "lonely.py"],
            compiler,
            mpy,
        );
        assert_built(compiler, &done);
        let stderr = project_builds::stderr(&done);
        assert!(
            stderr.contains("lonely.py defines scan() but has no task instance"),
            "[{}] {stderr}",
            compiler.name
        );
        assert!(!stderr.contains("scale.py"), "[{}] {stderr}", compiler.name);
    });
}

/// Measured before this check existed: `import math` in a library built
/// fine, activated fine, and FAULTED the first scan with the traceback
/// naming scale.py line 1. Now it never leaves the build.
#[test]
fn test_a_real_build_refuses_an_unresolvable_import() {
    for_each_compiler_with_mpy(|compiler, mpy| {
        let tmp = tempfile::tempdir().unwrap();
        let (out, done) = build_with(
            tmp.path(),
            compiler,
            mpy,
            &format!("import math\n{LIBRARY}"),
            TASK,
        );
        assert!(!done.status.success(), "[{}]", compiler.name);
        let stderr = project_builds::stderr(&done);
        assert!(
            stderr.contains("scale.py:1") && stderr.contains("no module 'math'"),
            "[{}] {stderr}",
            compiler.name
        );
        assert!(!out.exists(), "[{}]", compiler.name);
    });
}

/// Dead weight the artifact carries anyway - bytecode, a module executed
/// at VM init, a slot in the 16-file debug table. The import graph is
/// already built for the ordering, so saying it costs nothing.
#[test]
fn test_a_library_nothing_imports_is_named() {
    for_each_compiler_with_mpy(|compiler, mpy| {
        let tmp = tempfile::tempdir().unwrap();
        let (_, done) = build(tmp.path(), compiler, mpy);
        assert_built(compiler, &done);
        write(
            &tmp.path().join("spare.py"),
            "def helper():\n    return 42\n",
        );
        let done = build_project(
            tmp.path(),
            &tmp.path().join("b.wasm"),
            &["worker.py", "scale.py", "spare.py"],
            compiler,
            mpy,
        );
        assert_built(compiler, &done);
        let stderr = project_builds::stderr(&done);
        assert!(
            stderr.contains("nothing imports spare.py"),
            "[{}] {stderr}",
            compiler.name
        );
        // The library that IS imported is not mentioned.
        assert!(
            !stderr.contains("nothing imports scale.py"),
            "[{}] {stderr}",
            compiler.name
        );
    });
}

/// A `.py` that does not parse is neither a task nor a library until
/// something claims it.
///
/// Nothing imports it: it keeps the standing an unscheduled `.py` has
/// always had - left out, warned by name, unable to break a program it is
/// not part of, because writing a file and finishing it are two moments.
/// Something DOES import it: it is a library, so its syntax error is this
/// build's problem rather than an ImportError at activation, on a device.
#[test]
fn test_a_broken_file_breaks_the_build_only_when_something_imports_it() {
    for_each_compiler_with_mpy(|compiler, mpy| {
        let tmp = tempfile::tempdir().unwrap();
        let (_, done) = build(tmp.path(), compiler, mpy);
        assert_built(compiler, &done);

        write(
            &tmp.path().join("scratch.py"),
            "this is not python at all\n",
        );
        let build_with_scratch = || {
            build_project(
                tmp.path(),
                &tmp.path().join("b.wasm"),
                &["worker.py", "scale.py", "scratch.py"],
                compiler,
                mpy,
            )
        };

        let done = build_with_scratch();
        assert_built(compiler, &done);
        let stderr = project_builds::stderr(&done);
        assert!(
            stderr.contains("scratch.py is not valid Python"),
            "[{}] {stderr}",
            compiler.name
        );
        assert!(
            stderr.contains("nothing imports it"),
            "[{}] {stderr}",
            compiler.name
        );

        write(
            &tmp.path().join("worker.py"),
            &format!("import scratch\n{TASK}"),
        );
        let done = build_with_scratch();
        assert!(!done.status.success(), "[{}]", compiler.name);
        let stderr = project_builds::stderr(&done);
        assert!(
            stderr.contains("scratch.py") && stderr.contains("syntax error"),
            "[{}] {stderr}",
            compiler.name
        );
    });
}

/// Scheduling a library is the one place the rule bites back, so the
/// message has to name the fix rather than talk about a missing function.
#[test]
fn test_an_instance_naming_a_library_says_what_is_wrong() {
    for_each_compiler_with_mpy(|compiler, mpy| {
        let tmp = tempfile::tempdir().unwrap();
        let mut project = config();
        project["config"]["instances"][1]["pou"] = json!("scale");
        write(&tmp.path().join("scale.py"), LIBRARY);
        write(&tmp.path().join("worker.py"), TASK);
        write(&tmp.path().join("main.st"), MAIN_ST);
        write(&tmp.path().join("wasmplc.json"), &project.to_string());
        let done = build_project(
            tmp.path(),
            &tmp.path().join("b.wasm"),
            &["scale.py", "worker.py"],
            compiler,
            mpy,
        );
        assert!(!done.status.success(), "[{}]", compiler.name);
        let stderr = project_builds::stderr(&done);
        assert!(
            stderr.contains("no top-level `def scan():`"),
            "[{}] {stderr}",
            compiler.name
        );
        assert!(
            stderr.contains("nothing schedules a library"),
            "[{}] {stderr}",
            compiler.name
        );
    });
}
