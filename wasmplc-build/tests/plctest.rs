//! The headless PLC test harness (spec/languages.md §8.1), exercised the
//! way a test uses it - test_plctest.py in Rust, over src/plctest.rs.
//!
//! These tests are also the harness's worked example: `demo_ld.st` and
//! `demo_fbd.st` are the ladder and the function block diagram the
//! graphical pipeline produces, and everything below is what testing a
//! diagram looks like once it has been built. If you are here to learn the
//! API, read test_ladder_seal_in and test_fbd_warmup_timer and stop.
//!
//! Everything runs against a real scan_engine and the real compilers - a
//! harness whose own tests mocked the runtime would be proving nothing
//! about the runtime it exists to drive.

#[path = "support/plctest_harness.rs"]
mod plctest_harness;
mod support;

use std::path::Path;
use std::sync::RwLock;

use plctest_harness::{build, build_options, examples, generator_or_skip, panic_message};
use serde_json::{json, Value};
use support::{for_each_compiler, scan_engine_binary, Compiler};
use wasmplc_toolchain::plctest::{build_cache_artifacts, PlcProgram, PlcValue};

const LD: &str = "demo_ld.st";
const FBD: &str = "demo_fbd.st";

/// Runs `body` on an examples/ program, once per compiler. The build is
/// cached across tests by plctest itself; the scan engine is not (one
/// program per test, so no test can see another's state).
fn with_example(example: &str, body: impl Fn(&mut PlcProgram, &Compiler)) {
    let _shared = MEASURING
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    run_example(example, body);
}

fn run_example(example: &str, body: impl Fn(&mut PlcProgram, &Compiler)) {
    scan_engine_binary();
    for_each_compiler(&[], |compiler| {
        let mut plc = build(&examples().join(example), compiler);
        body(&mut plc, compiler);
    });
}

/// The tests of this binary run in parallel threads, each with its scan
/// engines and builds, where the Python suite ran one test at a time. A
/// test that MEASURES scans runs alone ([`with_example_measured`]): a scan
/// preempted by a neighbouring build is a measurement of the neighbour.
static MEASURING: RwLock<()> = RwLock::new(());

/// [`with_example`], with no other test of this binary running.
fn with_example_measured(example: &str, body: impl Fn(&mut PlcProgram, &Compiler)) {
    let _alone = MEASURING
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    run_example(example, body);
}

// -- the worked examples ---------------------------------------------------

/// The seal-in latch from demo_ld.st, as a test of the RUNG:
/// |--| start |--+--|/ halt |--( motor ), sealed by a motor contact.
#[test]
fn test_ladder_seal_in() {
    with_example(LD, |plc, _| {
        assert_eq!(
            plc.get("motor").unwrap(),
            false,
            "a cold-started latch must be open"
        );

        plc.set("start", true).unwrap();
        plc.tick(1).unwrap();
        assert_eq!(plc.get("motor").unwrap(), true);

        plc.set("start", false).unwrap(); // a momentary pushbutton, released
        plc.tick(1).unwrap();
        assert_eq!(
            plc.get("motor").unwrap(),
            true,
            "the seal-in contact should hold the rung"
        );

        plc.set("halt", true).unwrap();
        plc.tick(1).unwrap();
        assert_eq!(
            plc.get("motor").unwrap(),
            false,
            "the NC halt contact should break the rung"
        );

        plc.set("halt", false).unwrap();
        plc.tick(1).unwrap();
        assert_eq!(
            plc.get("motor").unwrap(),
            false,
            "and it must not re-latch on its own"
        );
    });
}

/// |P| is one execution wide. This is the assertion that is painful to
/// make by hand on real hardware and trivial here.
#[test]
fn test_ladder_edge_contact_fires_for_exactly_one_tick() {
    with_example(LD, |plc, _| {
        plc.set("jog", true).unwrap();
        plc.tick(1).unwrap();
        assert_eq!(plc.get("pulsed").unwrap(), true);

        plc.tick(1).unwrap();
        assert_eq!(
            plc.get("pulsed").unwrap(),
            false,
            "a rising-edge contact must not stay closed"
        );

        plc.set("jog", false).unwrap();
        plc.tick(1).unwrap();
        plc.set("jog", true).unwrap();
        plc.tick(1).unwrap();
        assert_eq!(
            plc.get("pulsed").unwrap(),
            true,
            "and it must fire again on the next rising edge"
        );
    });
}

/// demo_fbd.st: a latch feeding TON(PT := T#2s). Program time is driven by
/// advance(), so a two-second timer takes no wall-clock seconds to test.
#[test]
fn test_fbd_warmup_timer() {
    with_example(FBD, |plc, _| {
        plc.set("start", true).unwrap();
        plc.tick(1).unwrap();
        assert_eq!(plc.get("run").unwrap(), true);
        assert_eq!(
            plc.get("warm").unwrap(),
            false,
            "the timer has not elapsed yet"
        );

        plc.advance(1.0).unwrap();
        assert_eq!(plc.get("warm").unwrap(), false, "TON must not fire early");

        plc.advance(1.1).unwrap();
        assert_eq!(
            plc.get("warm").unwrap(),
            true,
            "TON should have elapsed by 2.1s"
        );

        plc.set("halt", true).unwrap();
        plc.tick(1).unwrap();
        assert_eq!(plc.get("run").unwrap(), false);
        assert_eq!(
            plc.get("warm").unwrap(),
            false,
            "dropping IN must reset the timer"
        );
    });
}

// -- the harness's own contracts -------------------------------------------

/// The whole reason tick() exists. demo_ld.st's task runs at T#10ms while
/// the scan engine cycles at 1ms, so one tick is ten cycles - a test that
/// stepped raw cycles would execute the program zero times and read a
/// stale value that looks exactly like a real one.
#[test]
fn test_tick_is_a_task_execution_not_a_scan_cycle() {
    with_example(LD, |plc, _| {
        assert_eq!(plc.interval_us().unwrap(), 10_000);

        let before = plc.scan_count().unwrap();
        plc.tick(1).unwrap();
        assert_eq!(plc.scan_count().unwrap() - before, 10);

        let before = plc.scan_count().unwrap();
        plc.tick(3).unwrap();
        assert_eq!(plc.scan_count().unwrap() - before, 30);
    });
}

/// A fraction of a tick is not observable, so asking for one must not
/// quietly advance nothing.
#[test]
fn test_advance_rounds_up_to_a_whole_tick() {
    with_example(LD, |plc, _| {
        let before = plc.scan_count().unwrap();
        plc.advance(0.001).unwrap(); // a tenth of one 10ms tick
        assert_eq!(plc.scan_count().unwrap() - before, 10);

        let before = plc.scan_count().unwrap();
        plc.advance(0.25).unwrap(); // 25 ticks
        assert_eq!(plc.scan_count().unwrap() - before, 250);
    });
}

/// scan_engine rejects a step of more than 1000 cycles; advancing minutes
/// of program time must still just work.
#[test]
fn test_long_runs_are_chunked_past_the_step_limit() {
    with_example(LD, |plc, _| {
        let before = plc.scan_count().unwrap();
        plc.advance(30.0).unwrap(); // 30_000 cycles = 30 step requests
        assert_eq!(plc.scan_count().unwrap() - before, 30_000);
    });
}

#[test]
fn test_symbols_by_short_name_and_by_full_path() {
    with_example(LD, |plc, _| {
        assert!(plc.symbols().contains(&"RES0.INSTANCE0.MOTOR".to_owned()));
        plc.set("RES0.INSTANCE0.START", true).unwrap();
        plc.tick(1).unwrap();
        let short = plc.get("motor").unwrap();
        let full = plc.get("RES0.INSTANCE0.MOTOR").unwrap();
        assert!(short == true && full == true);
        assert_eq!(
            plc.get("Motor").unwrap(),
            true,
            "names are matched case-insensitively, like IEC itself"
        );
        // A full path written before wasmplc-2, the configuration first, is
        // the same variable (wasmplc-core/spec/abi.md §4).
        assert!(plc.contains("CONFIG0.RES0.INSTANCE0.MOTOR"));
        assert_eq!(plc.get("CONFIG0.RES0.INSTANCE0.MOTOR").unwrap(), true);
    });
}

/// A typo'd variable must fail loudly - silently reading FALSE would make
/// a broken test pass.
#[test]
fn test_an_unknown_name_names_the_alternatives() {
    with_example(LD, |plc, _| {
        let why = plc.get("motr").unwrap_err();
        assert!(why.to_string().contains("motr"), "{why}");
        let why = plc.set("mot", true).unwrap_err();
        assert!(
            why.to_string().to_uppercase().contains("MOTOR"),
            "the near-miss should be suggested: {why}"
        );
    });
}

/// A TON's own pins live in the aux region: readable (that is what makes a
/// block's insides testable) and writable like any variable
/// (wasmplc-core/spec/abi.md §5c). What the block then does with it is its
/// own logic: matiec's TON leaves Q alone while timing, and clears it when
/// IN drops.
#[test]
fn test_function_block_pins_are_readable_and_writable() {
    with_example(FBD, |plc, _| {
        plc.set("start", true).unwrap();
        plc.tick(1).unwrap();
        assert_eq!(plc.get("RES0.INSTANCE0.WARMUP.IN").unwrap(), true);

        plc.set("RES0.INSTANCE0.WARMUP.Q", true).unwrap();
        plc.tick(1).unwrap();
        // PT is 2 s: not the timer's doing.
        assert_eq!(plc.get("RES0.INSTANCE0.WARMUP.Q").unwrap(), true);
        plc.set("halt", true).unwrap();
        plc.tick(1).unwrap();
        assert_eq!(plc.get("RES0.INSTANCE0.WARMUP.Q").unwrap(), false);
    });
}

/// A plain VAR with no address - an operator's setpoint - written, and the
/// program acts on it; a REAL written as a whole number is still a REAL (it
/// went in as integer bytes once).
#[test]
fn test_a_plain_variable_is_a_setpoint() {
    with_example("demo_setpoint.st", |plc, _| {
        plc.tick(1).unwrap();
        assert!(plc.get("setpoint").unwrap() == 20.0 && plc.get("hot").unwrap() == false);
        plc.set("setpoint", 60).unwrap();
        plc.tick(1).unwrap();
        assert!(plc.get("setpoint").unwrap() == 60.0 && plc.get("hot").unwrap() == true);
        plc.set("batches", 99).unwrap(); // VAR RETAIN
        plc.tick(1).unwrap();
        assert_eq!(plc.get("batches").unwrap(), 99);
    });
}

#[test]
fn test_snapshot_reads_every_variable_at_one_instant() {
    with_example(LD, |plc, _| {
        plc.set("start", true).unwrap();
        plc.tick(1).unwrap();
        let snap = plc.snapshot().unwrap();
        assert_eq!(snap["RES0.INSTANCE0.MOTOR"], true);
        assert_eq!(snap["RES0.INSTANCE0.START"], true);
        assert_eq!(snap["RES0.INSTANCE0.HALT"], false);
    });
}

/// Each test wants a power-cycled PLC, not whatever the last one left
/// behind.
#[test]
fn test_reset_cold_starts_the_program() {
    with_example(LD, |plc, _| {
        plc.set("start", true).unwrap();
        plc.tick(1).unwrap();
        assert_eq!(plc.get("motor").unwrap(), true);

        plc.reset().unwrap();
        plc.set("start", false).unwrap();
        plc.tick(1).unwrap();
        assert_eq!(
            plc.get("motor").unwrap(),
            false,
            "a cold start must not leave the latch sealed"
        );
        assert_eq!(plc.state().unwrap(), "STOP");
    });
}

// -- the diagram path (spec/graphical-languages.md §12) --------------------

/// The demo ladder as a DIAGRAM - `latch.ld` plus the project's
/// wasmplc.json - built headlessly through the Workbench's own generator,
/// once per compiler. No browser anywhere in this.
fn with_ladder_project(test: &str, body: impl Fn(&mut PlcProgram, &Compiler)) {
    scan_engine_binary();
    for_each_compiler(&[], |compiler| {
        if !generator_or_skip(test) {
            return;
        }
        let latch = examples().join("demo_ld_project").join("latch.ld");
        let mut plc = build(&latch, compiler);
        body(&mut plc, compiler);
    });
}

/// The whole point of §10: this is the same seal-in latch as
/// test_ladder_seal_in, but the source under test is the drawing rather
/// than hand-written ST. Before this, a diagram could only be tested by
/// clicking it.
#[test]
fn test_a_ladder_diagram_gets_a_regression_suite() {
    with_ladder_project("test_a_ladder_diagram_gets_a_regression_suite", |plc, _| {
        assert_eq!(plc.get("motor").unwrap(), false);

        plc.set("start", true).unwrap();
        plc.tick(1).unwrap();
        assert_eq!(plc.get("motor").unwrap(), true);

        plc.set("start", false).unwrap();
        plc.tick(1).unwrap();
        assert_eq!(
            plc.get("motor").unwrap(),
            true,
            "the seal-in contact should hold the rung"
        );

        plc.set("halt", true).unwrap();
        plc.tick(1).unwrap();
        assert_eq!(plc.get("motor").unwrap(), false);
    });
}

#[test]
fn test_the_diagrams_edge_contact_is_one_tick_wide() {
    with_ladder_project(
        "test_the_diagrams_edge_contact_is_one_tick_wide",
        |plc, _| {
            plc.set("jog", true).unwrap();
            plc.tick(1).unwrap();
            assert_eq!(plc.get("pulsed").unwrap(), true);
            plc.tick(1).unwrap();
            assert_eq!(plc.get("pulsed").unwrap(), false);
        },
    );
}

/// demo_ld.st and demo_ld_project/latch.ld are the same ladder by two
/// routes. headless_generate proves the TEXT matches; this proves the
/// RUNNING PROGRAMS do - which is the claim that actually matters.
#[test]
fn test_the_diagram_and_the_hand_written_example_behave_identically() {
    with_ladder_project(
        "test_the_diagram_and_the_hand_written_example_behave_identically",
        |ladder_project, compiler| {
            let mut hand_written = build(&examples().join(LD), compiler);
            assert_eq!(
                ladder_project.snapshot().unwrap().len(),
                7,
                "an empty snapshot would compare equal to anything"
            );
            for (start, halt, jog) in [(1, 0, 0), (0, 0, 0), (0, 1, 0), (0, 0, 1), (0, 0, 1)] {
                for plc in [&mut *ladder_project, &mut hand_written] {
                    plc.set("start", start == 1).unwrap();
                    plc.set("halt", halt == 1).unwrap();
                    plc.set("jog", jog == 1).unwrap();
                    plc.tick(1).unwrap();
                }
                assert_eq!(
                    ladder_project.snapshot().unwrap(),
                    hand_written.snapshot().unwrap()
                );
            }
        },
    );
}

const TRAP: &str = "PROGRAM Boom
VAR
    divisor AT %IW0 : INT;
    result AT %QW0 : INT;
END_VAR

result := 100 / divisor;

END_PROGRAM

CONFIGURATION Config0
    RESOURCE Res0 ON PLC
        TASK task0(INTERVAL := T#10ms, PRIORITY := 0);
        PROGRAM instance0 WITH task0 : Boom;
    END_RESOURCE
END_CONFIGURATION
";

/// The single most important thing this harness must not do: let a
/// crashed program look like a passing test. After a trap the process
/// image simply stops changing, so silence would read as a stable correct
/// value.
#[test]
fn test_a_trapping_program_raises_instead_of_reading_stale_values() {
    scan_engine_binary();
    for_each_compiler(&[], |compiler| {
        let folder = tempfile::tempdir().unwrap();
        let source = folder.path().join("boom.st");
        std::fs::write(&source, TRAP).unwrap();
        let mut plc = build(&source, compiler);
        plc.set("divisor", 0).unwrap();
        let fault = plc.tick(1).unwrap_err();
        assert!(fault.is_fault(), "{fault}");
        assert!(
            fault.to_string().contains("by zero"),
            "the trap text should reach the test: {fault}"
        );
        assert_eq!(plc.state().unwrap(), "FAULT");

        // And a fault must not poison the rest of the suite.
        plc.reset().unwrap();
        plc.set("divisor", 5).unwrap();
        plc.tick(1).unwrap();
        assert_eq!(plc.get("result").unwrap(), 20);
        assert_eq!(plc.state().unwrap(), "STOP");
    });
}

/// A diagram IS buildable here now (spec/graphical-languages.md §12), so
/// the interesting case is a bad one: the generator's own message has to
/// reach the test, not a generic build failure.
#[test]
fn test_a_broken_diagram_reports_the_document_error() {
    scan_engine_binary();
    for_each_compiler(&[], |compiler| {
        if !generator_or_skip("test_a_broken_diagram_reports_the_document_error") {
            return;
        }
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(
            folder.path().join("rungs.ld"),
            r#"{"kind": "ld", "version": 0, "pou": "X", "nodes": ["#,
        )
        .unwrap();
        let Err(why) = PlcProgram::build(&folder.path().join("rungs.ld"), &build_options(compiler))
        else {
            panic!("a broken diagram was built");
        };
        assert!(why.to_string().to_lowercase().contains("json"), "{why}");
    });
}

/// matiec asked for with none of its variables set. The Python test asked
/// for no compiler and passed on the WASMPLC_COMPILER=matiec an earlier
/// test's fixture left behind (alone it builds with iecf and fails); here
/// matiec is asked for, as the test means, and its variables are emptied
/// on the build's own environment (empty is unset).
#[test]
fn test_a_missing_matiec_is_reported_as_configuration() {
    let folder = tempfile::tempdir().unwrap();
    let source = folder.path().join("p.st");
    std::fs::write(&source, "PROGRAM P VAR END_VAR END_PROGRAM").unwrap();
    let options = wasmplc_toolchain::plctest::BuildOptions {
        environment: vec![
            ("WASMPLC_COMPILER".into(), "matiec".into()),
            ("WASMPLC_MATIEC_BIN".into(), String::new()),
            ("WASMPLC_MATIEC_LIB".into(), String::new()),
            ("WASMPLC_MATIEC_DIR".into(), String::new()),
        ],
        build_binary: Some(support::build_binary()),
        ..Default::default()
    };
    let Err(why) = PlcProgram::build(&source, &options) else {
        panic!("built with no matiec");
    };
    assert!(why.to_string().contains("WASMPLC_MATIEC_DIR"), "{why}");
}

/// matiec costs seconds; a suite that rebuilt per test would be too slow
/// to run on every save, which is the only cadence that matters. The cache
/// is the whole test binary's, shared by tests running in parallel, so it
/// is not cleared here: the two builds must give one artifact, held once.
#[test]
fn test_the_same_source_is_compiled_once() {
    scan_engine_binary();
    for_each_compiler(&[], |compiler| {
        let source = examples().join(LD);
        let artifact = build(&source, compiler).wasm().to_path_buf();
        let second = build(&source, compiler);
        assert_eq!(second.wasm(), artifact.as_path());
        let held = build_cache_artifacts()
            .into_iter()
            .filter(|cached| *cached == artifact)
            .count();
        assert_eq!(held, 1);
    });
}

/// A built program is kept in the XDG cache, in one folder for its key,
/// and reused from there: a temporary folder made for each build and
/// never removed left hundreds of `plctest-build-*` folders in /tmp a test
/// run (2026-12-17).
#[test]
fn test_a_build_is_kept_in_the_cache_folder_not_a_new_temporary_one() {
    scan_engine_binary();
    let temporary_folders_of_plctest = || {
        std::fs::read_dir(std::env::temp_dir())
            .map(|entries| {
                entries
                    .filter_map(Result::ok)
                    .filter(|e| e.file_name().to_string_lossy().starts_with("plctest-"))
                    .count()
            })
            .unwrap_or(0)
    };
    for_each_compiler(&[], |compiler| {
        let cache_home = tempfile::tempdir().expect("a cache home");
        let mut options = build_options(compiler);
        // Pushed last, so it wins over the test binary's cache home.
        options.environment.push((
            "XDG_CACHE_HOME".into(),
            cache_home.path().to_string_lossy().into_owned(),
        ));
        let before = temporary_folders_of_plctest();
        let source = examples().join(LD);
        let first = PlcProgram::build(&source, &options).expect("built");
        let artifact = first.wasm().to_path_buf();
        let root = cache_home.path().join("wasmplc").join("plctest");
        assert!(artifact.starts_with(&root), "{}", artifact.display());
        assert_eq!(artifact.file_name().unwrap(), "demo_ld.wasm");
        let entry = artifact.parent().unwrap();
        assert_eq!(entry.parent().unwrap(), root.as_path());
        let second = PlcProgram::build(&source, &options).expect("built again");
        assert_eq!(second.wasm(), artifact.as_path());
        // One entry, holding the module and the one folder it was built in.
        let entries: Vec<_> = std::fs::read_dir(&root).unwrap().collect();
        assert_eq!(entries.len(), 1);
        let mut held: Vec<String> = std::fs::read_dir(entry)
            .unwrap()
            .map(|e| {
                let name = e.unwrap().file_name().to_string_lossy().into_owned();
                if name.starts_with("build-") {
                    "build-".to_owned()
                } else {
                    name
                }
            })
            .collect();
        held.sort();
        assert_eq!(held, ["build-", "demo_ld.wasm"]);
        // Other tests run meanwhile, and none of them makes one either.
        assert!(temporary_folders_of_plctest() <= before);
    });
}

// -- timing (spec/languages.md §8.1) ---------------------------------------
//
// What these pin is the CONTRACT, not the speed: that a measurement covers
// exactly the ticks it was asked for, that the one-way bound fails on a
// program that cannot fit, and that a baseline is never silently rewritten.

#[test]
fn test_measure_covers_only_the_ticks_it_was_asked_for() {
    with_example(LD, |plc, _| {
        plc.tick(50).unwrap(); // noise before the measurement
        let window = plc.measure(30, 5).unwrap();
        // The window counts SCANS while the API counts task TICKS, and this
        // program's task is slower than the scan period - so 30 ticks is 30
        // x (task interval / scan period) scans, and neither the 50 earlier
        // ticks nor the 5 warm-up ones are in it.
        let per_tick = (plc.interval_us().unwrap() as f64 / window["interval_us"].as_f64().unwrap())
            .round_ties_even() as i64;
        assert_eq!(window["scans"], json!(30 * per_tick));
    });
}

/// Nothing is tick-driven under `step`, so lateness there is undefined
/// rather than merely unmeasured - offering the number would invite it to
/// be believed.
#[test]
fn test_timing_does_not_offer_jitter() {
    with_example(LD, |plc, _| {
        plc.tick(10).unwrap();
        assert!(plc.timing(false).unwrap().get("jitter").is_none());
        assert!(plc.timing(false).unwrap().get("execution").is_some());
    });
}

#[test]
fn test_assert_fits_passes_a_program_that_fits() {
    with_example_measured(LD, |plc, _| {
        let window = plc.assert_fits(0.5, 50).unwrap();
        assert!(
            window["execution"]["max_us"].as_f64().unwrap()
                <= window["interval_us"].as_f64().unwrap() * 0.5
        );
    });
}

#[test]
fn test_assert_fits_fails_and_says_it_ran_in_easier_conditions() {
    with_example(LD, |plc, _| {
        let message = panic_message(|| {
            plc.assert_fits(0.000001, 20).unwrap();
        });
        assert!(message.contains("kinder than a device"), "{message}");
    });
}

fn read_json(path: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

#[test]
fn test_a_missing_baseline_is_recorded_rather_than_failed() {
    with_example(LD, |plc, _| {
        let folder = tempfile::tempdir().unwrap();
        let base = folder.path().join("baselines").join("motor.json");
        plc.assert_no_slower_than(&base, 0.25, 30, None).unwrap();
        assert!(base.exists(), "the first run should record, not fail");
        assert!(read_json(&base)["mean_us"].as_f64().unwrap() >= 0.0);
    });
}

#[test]
fn test_a_slow_program_fails_against_its_baseline() {
    with_example(LD, |plc, _| {
        let folder = tempfile::tempdir().unwrap();
        let base = folder.path().join("motor.json");
        // A baseline this program cannot possibly match: whole microseconds
        // would make a min-based comparison meaningless here (a fast ladder
        // scan reports 0), which is why the comparison is on the mean.
        std::fs::write(&base, json!({"mean_us": 0.001, "ticks": 30}).to_string()).unwrap();
        let message = panic_message(|| {
            plc.assert_no_slower_than(&base, 0.25, 30, None).unwrap();
        });
        assert!(message.contains("slower"), "{message}");
        assert!(
            message.contains("PLCTEST_UPDATE_BASELINE=1"),
            "the failure has to say how to re-record deliberately: {message}"
        );
    });
}

#[test]
fn test_a_baseline_is_only_rewritten_when_asked() {
    with_example(LD, |plc, _| {
        let folder = tempfile::tempdir().unwrap();
        let base = folder.path().join("motor.json");
        std::fs::write(&base, json!({"mean_us": 0.001, "ticks": 30}).to_string()).unwrap();
        panic_message(|| {
            plc.assert_no_slower_than(&base, 0.25, 30, None).unwrap();
        });
        assert_eq!(
            read_json(&base)["mean_us"],
            json!(0.001),
            "a failing run rewrote its own bar"
        );
        plc.assert_no_slower_than(&base, 0.25, 30, Some(true))
            .unwrap();
        assert_ne!(read_json(&base)["mean_us"], json!(0.001));
    });
}

/// TIME/DATE/TOD/DT come out of the program's seconds + nanoseconds as a
/// span, a date, a time of day and a date and time (the Python's
/// timedelta/date/time/datetime), a STRING as text
/// (wasmplc-core/spec/abi.md §6).
#[test]
fn test_time_date_and_string_read_as_pythons_own_types() {
    with_example("demo_time_types.st", |plc, _| {
        plc.tick(2).unwrap();
        assert_eq!(
            plc.get("ELAPSED").unwrap(),
            PlcValue::time_ms(1500 + 2 * 10)
        );
        assert_eq!(
            plc.get("HALF").unwrap(),
            PlcValue::time_ms((1500 + 2 * 10) / 2)
        );
        assert_eq!(
            plc.get("SHIFT_START").unwrap(),
            PlcValue::TimeOfDay {
                hour: 14,
                minute: 30,
                second: 17,
                microsecond: 250_000
            }
        );
        assert_eq!(
            plc.get("STAMP").unwrap(),
            PlcValue::DateTime {
                year: 2026,
                month: 10,
                day: 4,
                hour: 14,
                minute: 30,
                second: 17,
                microsecond: 0
            }
        );
        assert_eq!(
            plc.get("TODAY").unwrap(),
            PlcValue::Date {
                year: 2026,
                month: 10,
                day: 4
            }
        );
        assert_eq!(plc.get("HOLD").unwrap(), PlcValue::time_ms(5000));
        assert_eq!(plc.get("NOTE").unwrap(), "kept");
        assert_eq!(
            plc.get("SINCE").unwrap(),
            PlcValue::Date {
                year: 2000,
                month: 1,
                day: 1
            }
        );
    });
}

/// Every value plctest.py read, read again here: the Python's golden
/// snapshots (every example, each compiler, after 1, 3 and 25 ticks, each
/// symbol as `repr()`), made outside the repository. Asked for with
/// `WASMPLC_GOLDEN_DIR=<dir> cargo test --test plctest -- --ignored`.
#[test]
#[ignore = "needs the Python's golden snapshots (WASMPLC_GOLDEN_DIR)"]
fn golden_snapshots_read_as_the_python_read_them() {
    scan_engine_binary();
    let directory = std::env::var("WASMPLC_GOLDEN_DIR")
        .expect("set WASMPLC_GOLDEN_DIR to the directory of the Python's golden cases");
    let text = std::fs::read_to_string(Path::new(&directory).join("plctest/snapshots.json"))
        .expect("plctest/snapshots.json");
    let cases: Vec<Value> = serde_json::from_str(&text).expect("golden cases are JSON");
    let (mut matched, mut values) = (0, 0);
    for case in &cases {
        let compiler = support::installed_compiler(match case["compiler"].as_str() {
            Some("iecf") => "iecf",
            _ => "matiec",
        })
        .expect("the compilers the goldens were made with");
        let source = support::toolchain_dir().join(case["source"].as_str().unwrap());
        let label = format!("[{}] {}", compiler.name, source.display());
        let built = PlcProgram::build(&source, &build_options(&compiler));
        if case.get("error").is_some() {
            assert!(built.is_err(), "{label}: the Python could not build it");
            matched += 1;
            continue;
        }
        let mut plc = built.unwrap_or_else(|why| panic!("{label}: {why}"));
        assert_eq!(
            json!(plc.interval_us().unwrap()),
            case["interval_us"],
            "{label}"
        );
        for step in case["steps"].as_array().unwrap() {
            plc.tick(step["ticks"].as_i64().unwrap()).unwrap();
            for (path, expected) in step["values"].as_object().unwrap() {
                let read = match plc.get(path) {
                    Ok(value) => value.python_repr(),
                    Err(why) => format!("error: {why}"),
                };
                assert_eq!(&json!(read), expected, "{label} {path}");
                values += 1;
            }
        }
        matched += 1;
    }
    eprintln!(
        "{matched} of {} cases matched, {values} values",
        cases.len()
    );
}
