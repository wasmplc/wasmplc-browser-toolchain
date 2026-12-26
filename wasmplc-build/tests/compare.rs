//! plccompare: one project built with matiec and with iecf, compared scan
//! by scan (wasmplc-core/spec/abi-revision.md §11, step 5) - test_compare.py
//! in Rust, over src/plccompare.rs and the `wasmplc-compare` command.
//!
//! Both compilers and the scan engine are real here; a comparison of two
//! fakes would say nothing of either. The differences asserted below are
//! not bugs kept alive: they are where iecf follows IEC 61131-3 and matiec
//! does not (wasmplc-toolchain/wasmplc-build/IECF.md, "Where a program behaves differently"),
//! and the tool is only worth having if it reports them.
//!
//! Every test needs both compilers, as the Python's `matiec_paths` and
//! `iecf_bin` fixtures: without one it skips, saying which.

#[path = "support/plctest_harness.rs"]
mod plctest_harness;
mod support;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use plctest_harness::{build_options, examples};
use serde_json::json;
use support::{installed_compiler, isolated_cache_home, scan_engine_binary};
use wasmplc_toolchain::plccompare::{compare, compare_programs, CompareOptions, Report};
use wasmplc_toolchain::plctest::{BuildOptions, PlcProgram, PlcValue};

const CONFIG: &str = "
CONFIGURATION Config0
    RESOURCE Res0 ON PLC
        TASK task0(INTERVAL := T#{interval}, PRIORITY := 0);
        PROGRAM instance0 WITH task0 : main;
    END_RESOURCE
END_CONFIGURATION
";

/// The options both builds share - matiec's paths and iecf's binary, the
/// cache, the cargo-built `wasmplc-build` - or None, having said which
/// compiler is missing.
fn both_compilers(test: &str) -> Option<BuildOptions> {
    scan_engine_binary();
    let mut options = None;
    let mut environment = Vec::new();
    for name in ["matiec", "iecf"] {
        match installed_compiler(name) {
            Err(why) => {
                eprintln!("{test}: skipped: {why}");
                return None;
            }
            Ok(compiler) => {
                let mut each = build_options(&compiler);
                environment.extend(
                    each.environment
                        .drain(..)
                        .filter(|(key, _)| key != "WASMPLC_COMPILER"),
                );
                if name == "matiec" {
                    options = Some(each);
                }
            }
        }
    }
    let mut options = options.expect("matiec's options");
    options.compiler = None;
    options.environment = environment;
    Some(options)
}

/// A one-compiler build of `source`, for the tests of compare_programs.
fn one(source: &Path, compiler: &str) -> PlcProgram {
    let compiler = installed_compiler(match compiler {
        "iecf" => "iecf",
        _ => "matiec",
    })
    .expect("checked by both_compilers");
    PlcProgram::build(source, &build_options(&compiler)).unwrap()
}

fn source(folder: &Path, name: &str, body: &str, interval: &str) -> PathBuf {
    let path = folder.join(name);
    std::fs::write(
        &path,
        format!("{body}{}", CONFIG.replace("{interval}", interval)),
    )
    .unwrap();
    path
}

fn run(source: &Path, build: &BuildOptions, options: CompareOptions) -> Report {
    compare(source, build, &options).unwrap_or_else(|why| panic!("{}: {why}", source.display()))
}

fn scans(n: u64) -> CompareOptions {
    CompareOptions {
        scans: n,
        ..CompareOptions::default()
    }
}

fn press_at_2() -> Option<Vec<serde_json::Value>> {
    Some(vec![json!({"scan": 2, "set": {"start": true}})])
}

/// Inputs driven at random, the same to both: the image and every variable
/// both tables have agree after each of 400 scans.
#[test]
fn test_a_program_both_compile_alike_is_the_same() {
    let Some(build) = both_compilers("test_a_program_both_compile_alike_is_the_same") else {
        return;
    };
    for example in ["demo_ld.st", "demo_fbd.st", "demo_fb_aux.st"] {
        let report = run(
            &examples().join(example),
            &build,
            CompareOptions {
                scans: 400,
                seed: Some(11),
                ..CompareOptions::default()
            },
        );
        assert!(report.same(), "[{example}] {}", report.text());
        assert_eq!(report.scans, 400, "[{example}]");
        assert!(report.image_bytes > 0 && report.compared > 0, "[{example}]");
        assert!(report.text().contains("the same"), "[{example}]");
    }
}

#[test]
fn test_two_tasks_at_two_rates_are_the_same() {
    let Some(build) = both_compilers("test_two_tasks_at_two_rates_are_the_same") else {
        return;
    };
    let report = run(&examples().join("demo_multitask.st"), &build, scans(200));
    assert!(report.same(), "{}", report.text());
    assert_eq!(report.image_bytes, 8);
}

#[test]
fn test_a_project_directory_is_compared() {
    let Some(build) = both_compilers("test_a_project_directory_is_compared") else {
        return;
    };
    let report = run(
        &examples().join("demo_ld_project"),
        &build,
        CompareOptions {
            scans: 100,
            seed: Some(2),
            ..CompareOptions::default()
        },
    );
    assert!(report.same(), "{}", report.text());
}

/// iecf runs a step's actions from the scan after it is entered and gives
/// a P action its final scan; matiec runs them in the scan of the
/// transition, once (iecf's docs/dependencies.md, SFC). `start` rises
/// before scan 3: matiec has `running` then, iecf one scan later.
#[test]
fn test_a_chart_differs_from_the_scan_its_step_is_entered() {
    let Some(build) = both_compilers("test_a_chart_differs_from_the_scan_its_step_is_entered")
    else {
        return;
    };
    let report = run(
        &examples().join("demo_sfc.st"),
        &build,
        CompareOptions {
            scans: 20,
            stimulus: press_at_2(),
            ..CompareOptions::default()
        },
    );
    assert!(!report.same());
    let running = report
        .differences
        .iter()
        .find(|d| d.name == "RES0.INSTANCE0.RUNNING")
        .expect("running differs");
    assert_eq!(
        (running.scan, running.what, &running.values),
        (3, "image", &(PlcValue::Bool(true), PlcValue::Bool(false)))
    );
    // `==` is Python's, where TRUE is also 1: these are read as BOOLs.
    assert!(matches!(
        running.values,
        (PlcValue::Bool(true), PlcValue::Bool(false))
    ));
    assert_eq!(report.scans, 3, "it stops at the first scan that differs");
    assert!(report
        .text()
        .contains("scan 3: RES0.INSTANCE0.RUNNING: matiec TRUE, iecf FALSE"));
    assert!(
        report.notes.iter().any(|n| n.contains("only iecf shows")),
        "the chart's step times"
    );
}

#[test]
fn test_keep_going_counts_the_scans_a_thing_differed_in() {
    let Some(build) = both_compilers("test_keep_going_counts_the_scans_a_thing_differed_in") else {
        return;
    };
    let report = run(
        &examples().join("demo_sfc.st"),
        &build,
        CompareOptions {
            scans: 20,
            stimulus: press_at_2(),
            keep_going: true,
            ..CompareOptions::default()
        },
    );
    assert_eq!(report.scans, 20);
    let by_name = |name: &str| {
        report
            .differences
            .iter()
            .find(|d| d.name == name)
            .unwrap_or_else(|| panic!("{name} differs: {}", report.text()))
    };
    // `running` is late by the one scan; the P action's count is one more
    // with iecf from its final scan on, for the rest of the run.
    assert_eq!(by_name("RES0.INSTANCE0.RUNNING").scans, 1);
    let entries = by_name("RES0.INSTANCE0.ENTRIES");
    assert!(entries.values.0 == 1 && entries.values.1 == 0 && entries.scans == 17);
    assert!(report.text().contains("(and in 16 more scans)"));
}

/// demo_switch.st has `dout0 AT %QX0.0` and `pv AT %QW0`: one memory with
/// iecf, two variables with matiec. An `sp` of 3 is also `di0` and `di1`,
/// its two low bits: in the first scan `dout0 := TRUE` makes iecf's `pv` 1
/// before it is added to the total, and matiec's stays 0. The total
/// differs from that scan on.
#[test]
fn test_two_variables_at_one_address_differ_outside_the_image() {
    let Some(build) = both_compilers("test_two_variables_at_one_address_differ_outside_the_image")
    else {
        return;
    };
    let stimulus = Some(vec![json!({"scan": 0, "set": {"sp": 3}})]);
    let switch = examples().join("demo_switch.st");
    let report = run(
        &switch,
        &build,
        CompareOptions {
            scans: 10,
            stimulus: stimulus.clone(),
            ..CompareOptions::default()
        },
    );
    let first = &report.differences[0];
    assert!(first.values.0 == 0.0 && first.values.1 == 1.0 && first.scan == 1);
    let what: Vec<(&str, &str)> = report
        .differences
        .iter()
        .map(|d| (d.what, d.name.as_str()))
        .collect();
    assert_eq!(what, [("value", "RES0.INSTANCE0.TOTALIZER")]);
    // The image alone differs a scan later: matiec copies `pv` out and then
    // `dout0`, FALSE, over its lowest bit.
    let image = run(
        &switch,
        &build,
        CompareOptions {
            scans: 10,
            stimulus,
            image_only: true,
            ..CompareOptions::default()
        },
    );
    assert_eq!(image.compared, 0);
    let mut seen: Vec<(String, u64, PlcValue, PlcValue)> = image
        .differences
        .iter()
        .map(|d| {
            (
                d.name.clone(),
                d.scan,
                d.values.0.clone(),
                d.values.1.clone(),
            )
        })
        .collect();
    seen.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        seen,
        [
            (
                "RES0.INSTANCE0.DOUT0".to_owned(),
                2,
                PlcValue::Bool(false),
                PlcValue::Bool(true)
            ),
            (
                "RES0.INSTANCE0.PV".to_owned(),
                2,
                PlcValue::Int(2),
                PlcValue::Int(3)
            ),
        ]
    );
}

#[test]
fn test_both_stopping_at_one_scan_is_the_same() {
    let Some(build) = both_compilers("test_both_stopping_at_one_scan_is_the_same") else {
        return;
    };
    let folder = tempfile::tempdir().unwrap();
    let src = source(
        folder.path(),
        "stops.st",
        "PROGRAM main
VAR
    d AT %IW0 : INT;
END_VAR
VAR
    q AT %QW0 : INT;
END_VAR
VAR
    n : INT;
END_VAR
n := n + 1;
IF n > 4 THEN
    q := 100 / d;
END_IF;
END_PROGRAM
",
        "10ms",
    );
    let report = run(&src, &build, scans(50));
    assert!(report.same(), "{}", report.text());
    assert_eq!(report.scans, 5);
    assert!(report
        .notes
        .iter()
        .any(|n| n.starts_with("both stopped at scan 5")));
    assert!(report
        .notes
        .iter()
        .any(|n| n.contains("division by zero in MAIN, line 13")));
}

/// A scan that traps leaves its tick unfinished. The cold restart after it
/// starts the program over: its first scan runs the task once. The matiec
/// glue kept the trapped tick's time, and ran the task twice on that scan -
/// found by a comparison run after one that stopped.
#[test]
fn test_a_cold_restart_after_a_fault_runs_the_first_scan_once() {
    if both_compilers("test_a_cold_restart_after_a_fault_runs_the_first_scan_once").is_none() {
        return;
    }
    for compiler in ["matiec", "iecf"] {
        let folder = tempfile::tempdir().unwrap();
        let src = source(
            folder.path(),
            "restart.st",
            "PROGRAM main
VAR
    n : INT;
    d : INT;
END_VAR
n := n + 1;
IF n > 3 THEN
    n := 100 / d;
END_IF;
END_PROGRAM
",
            "10ms",
        );
        let mut prog = one(&src, compiler);
        prog.reset().unwrap();
        let fault = prog.tick(4).unwrap_err();
        assert!(fault.is_fault(), "[{compiler}] {fault}");
        prog.reset().unwrap();
        prog.tick(1).unwrap();
        assert_eq!(prog.get("n").unwrap(), 1, "[{compiler}]");
        prog.tick(1).unwrap();
        assert_eq!(prog.get("n").unwrap(), 2, "[{compiler}]");
    }
}

/// Ed.3's references (REF_TO, REF(), ^, NULL): matiec takes them only with
/// -r, which the build passes (MATIEC.md §1).
#[test]
fn test_references_build_with_both_and_are_the_same() {
    let Some(build) = both_compilers("test_references_build_with_both_and_are_the_same") else {
        return;
    };
    let folder = tempfile::tempdir().unwrap();
    let src = source(
        folder.path(),
        "refs.st",
        "FUNCTION_BLOCK bump
VAR_INPUT r : REF_TO INT; inc : INT; END_VAR
VAR_OUTPUT seen : INT; none : BOOL; END_VAR
none := r = NULL;
IF NOT none THEN
    seen := r^ + inc;
END_IF;
END_FUNCTION_BLOCK

PROGRAM main
VAR
    v AT %IW0 : INT;
END_VAR
VAR
    q AT %QW0 : INT;
    qnone AT %QX2.0 : BOOL;
END_VAR
VAR
    a, b : INT;
    r : REF_TO INT;
    f : bump;
END_VAR
a := v;
b := v * 2;
IF v MOD 3 = 0 THEN
    r := REF(a);
ELSIF v MOD 3 = 1 THEN
    r := REF(b);
ELSE
    r := NULL;
END_IF;
f(r := r, inc := 1);
q := f.seen;
qnone := f.none;
END_PROGRAM
",
        "10ms",
    );
    let report = run(
        &src,
        &build,
        CompareOptions {
            scans: 300,
            seed: Some(5),
            ..CompareOptions::default()
        },
    );
    assert!(report.same(), "{}", report.text());
    assert!(report.image_bytes == 5 && report.compared > 0);
}

/// Two sources, one compiler - compare_programs takes any two loaded
/// programs, which is how a difference only one side has is made.
#[test]
fn test_one_stopping_alone_is_a_difference() {
    if both_compilers("test_one_stopping_alone_is_a_difference").is_none() {
        return;
    }
    let body = "PROGRAM main
VAR
    q AT %QW0 : INT;
END_VAR
VAR
    n : INT;
END_VAR
n := n + 1;
q := 100 / {divisor};
END_PROGRAM
";
    let folder = tempfile::tempdir().unwrap();
    let first = source(
        folder.path(),
        "one.st",
        &body.replace("{divisor}", "(3 - n)"),
        "10ms",
    );
    let other = source(
        folder.path(),
        "other.st",
        &body.replace("{divisor}", "(3 + n)"),
        "10ms",
    );
    let (mut a, mut b) = (one(&first, "iecf"), one(&other, "iecf"));
    let report = compare_programs(
        &mut a,
        &mut b,
        ("one", "other"),
        &CompareOptions {
            scans: 10,
            keep_going: true,
            ..CompareOptions::default()
        },
    )
    .unwrap();
    let stop: Vec<_> = report
        .differences
        .iter()
        .filter(|d| d.what == "stop")
        .collect();
    assert!(stop.len() == 1 && stop[0].scan == 3);
    let PlcValue::Str(fault) = &stop[0].values.0 else {
        panic!("a stop's value is its text");
    };
    assert!(fault.contains("division by zero") && stop[0].values.1 == "running");
    let q = report
        .differences
        .iter()
        .find(|d| d.name == "RES0.INSTANCE0.Q")
        .expect("q differs");
    assert!(q.scan == 1 && q.what == "image" && q.values.0 == 50 && q.values.1 == 25);
    assert!(report.text().starts_with("one against other: 3 scans"));
}

#[test]
fn test_another_interval_is_said_before_anything_runs() {
    if both_compilers("test_another_interval_is_said_before_anything_runs").is_none() {
        return;
    }
    let body = "PROGRAM main\nVAR\n    q AT %QW0 : INT;\nEND_VAR\nq := q + 1;\nEND_PROGRAM\n";
    let folder = tempfile::tempdir().unwrap();
    let fast = source(folder.path(), "fast.st", body, "10ms");
    let slow = source(folder.path(), "slow.st", body, "20ms");
    let (mut a, mut b) = (one(&fast, "iecf"), one(&slow, "iecf"));
    let report =
        compare_programs(&mut a, &mut b, ("fast", "slow"), &CompareOptions::default()).unwrap();
    assert_eq!(report.scans, 0);
    let what: Vec<_> = report
        .differences
        .iter()
        .map(|d| (d.what, d.values.clone()))
        .collect();
    assert_eq!(
        what,
        [("layout", (PlcValue::Int(10000), PlcValue::Int(20000)))]
    );
}

/// `wasmplc-compare` with `args`, told the compilers on its own
/// environment (the Python test called plccompare.main in-process).
fn command(args: &[&str]) -> Output {
    let iecf = installed_compiler("iecf").expect("checked by both_compilers");
    let mut command = Command::new(env!("CARGO_BIN_EXE_wasmplc-compare"));
    command
        .args(args)
        .env("XDG_CACHE_HOME", isolated_cache_home())
        .env("WASMPLC_BUILD_BIN", support::build_binary())
        .env_remove("WASMPLC_COMPILER");
    for (name, value) in iecf.environment {
        if name != "WASMPLC_COMPILER" {
            command.env(name, value);
        }
    }
    command.output().expect("wasmplc-compare runs")
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn test_the_command_says_it_and_exits_on_it() {
    if both_compilers("test_the_command_says_it_and_exits_on_it").is_none() {
        return;
    }
    let ld = examples().join("demo_ld.st");
    let done = command(&[ld.to_str().unwrap(), "--scans", "50", "--random", "1"]);
    assert_eq!(
        done.status.code(),
        Some(0),
        "{}{}",
        stdout(&done),
        stderr(&done)
    );
    let out = stdout(&done);
    assert_eq!(out.lines().next(), Some("plccompare: demo_ld.st"));
    assert!(
        out.contains("matiec against iecf: 50 scans, an image of 2 bytes, 2 other variables"),
        "{out}"
    );

    let folder = tempfile::tempdir().unwrap();
    let presses = folder.path().join("presses.json");
    std::fs::write(
        &presses,
        json!([{"scan": 2, "set": {"start": true}}]).to_string(),
    )
    .unwrap();
    let sfc = examples().join("demo_sfc.st");
    let done = command(&[
        sfc.to_str().unwrap(),
        "--stimulus",
        presses.to_str().unwrap(),
    ]);
    assert_eq!(
        done.status.code(),
        Some(1),
        "{}{}",
        stdout(&done),
        stderr(&done)
    );
    assert!(stdout(&done).contains("first at scan 3"));
}

#[test]
fn test_what_cannot_be_run_exits_2() {
    if both_compilers("test_what_cannot_be_run_exits_2").is_none() {
        return;
    }
    // Instruction List: matiec compiles it, iecf says why it does not.
    let il = examples().join("demo_il.il");
    let done = command(&[il.to_str().unwrap()]);
    assert_eq!(done.status.code(), Some(2));
    let err = stderr(&done);
    assert!(
        err.starts_with("plccompare: building demo_il.il failed") && err.contains("E0008"),
        "{err}"
    );

    let folder = tempfile::tempdir().unwrap();
    let bad = folder.path().join("bad.json");
    std::fs::write(&bad, r#"{"scan": 1}"#).unwrap();
    let ld = examples().join("demo_ld.st");
    let done = command(&[ld.to_str().unwrap(), "--stimulus", bad.to_str().unwrap()]);
    assert_eq!(done.status.code(), Some(2));
    assert!(stderr(&done).contains("not a list of"), "{}", stderr(&done));

    let done = command(&[ld.to_str().unwrap(), "--scans", "0"]);
    assert_eq!(done.status.code(), Some(2));
}
