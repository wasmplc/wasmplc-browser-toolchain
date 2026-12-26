//! The current-task marker (wasmplc-core/spec/abi.md §3b), the matiec half
//! test_task_marker.py checks by importing matiec_tasks: the dispatch sites
//! really get instrumented (a `--wrap` implementation built and exported
//! cleanly and silently recorded nothing, so "it links" proves nothing).
//! The end-to-end build (test_marker_tracks_the_running_task) runs
//! `wasmplc-build`, once per installed compiler.
//!
//! Like the Python, these skip - saying so - where matiec is not set up
//! (WASMPLC_MATIEC_DIR, or WASMPLC_MATIEC_BIN and WASMPLC_MATIEC_LIB).

mod support;

use std::path::{Path, PathBuf};
use std::process::Command;

use wasmplc_toolchain::matiec_tasks::{instrument_task_dispatch, parse_tasks};

const TWO_TASKS: &str = "\
PROGRAM fast_p
VAR beats : DINT; END_VAR
    beats := beats + 1;
END_PROGRAM

PROGRAM slow_p
VAR ticks : DINT; END_VAR
    ticks := ticks + 1;
END_PROGRAM

CONFIGURATION Config0
    RESOURCE Res0 ON PLC
        TASK Fast(INTERVAL := T#1ms, PRIORITY := 0);
        TASK Slow(INTERVAL := T#10ms, PRIORITY := 1);
        PROGRAM Inst0 WITH Fast : fast_p;
        PROGRAM Inst1 WITH Slow : slow_p;
    END_RESOURCE
END_CONFIGURATION
";

// Two tasks driving instances of the SAME program type: one POU body, so
// the marker cannot distinguish them and must be omitted entirely.
const SHARED_POU: &str = "\
PROGRAM shared_p
VAR beats : DINT; END_VAR
    beats := beats + 1;
END_PROGRAM

CONFIGURATION Config0
    RESOURCE Res0 ON PLC
        TASK Fast(INTERVAL := T#1ms, PRIORITY := 0);
        TASK Slow(INTERVAL := T#10ms, PRIORITY := 1);
        PROGRAM Inst0 WITH Fast : shared_p;
        PROGRAM Inst1 WITH Slow : shared_p;
    END_RESOURCE
END_CONFIGURATION
";

/// matiec's binary and library as the build's matiec_env finds them, or
/// None (the test then skips, as the Python's fixture does).
fn matiec_paths() -> Option<(PathBuf, PathBuf)> {
    let dir = std::env::var_os("WASMPLC_MATIEC_DIR").map(PathBuf::from);
    let bin = std::env::var_os("WASMPLC_MATIEC_BIN")
        .map(PathBuf::from)
        .or_else(|| dir.as_ref().map(|d| d.join("iec2c")))?;
    let lib = std::env::var_os("WASMPLC_MATIEC_LIB")
        .map(PathBuf::from)
        .or_else(|| dir.as_ref().map(|d| d.join("lib")))?;
    if !bin.exists() || !lib.is_dir() {
        return None;
    }
    Some((bin, lib))
}

fn iec2c(source: &str) -> Option<(tempfile::TempDir, PathBuf)> {
    let Some((bin, lib)) = matiec_paths() else {
        eprintln!("skipped: matiec not configured (WASMPLC_MATIEC_DIR) - see wasmplc-toolchain/wasmplc-build/MATIEC.md");
        return None;
    };
    let tmp = tempfile::Builder::new()
        .prefix("task-marker-")
        .tempdir()
        .unwrap();
    let src = tmp.path().join("src.st");
    std::fs::write(&src, source).unwrap();
    let gen = tmp.path().join("gen");
    std::fs::create_dir(&gen).unwrap();
    let status = Command::new(bin)
        .args(["-f", "-l", "-p", "-r", "-R", "-I"])
        .arg(lib)
        .arg("-T")
        .arg(&gen)
        .arg(&src)
        .output()
        .unwrap();
    assert!(
        status.status.success(),
        "iec2c: {}",
        String::from_utf8_lossy(&status.stderr)
    );
    Some((tmp, gen))
}

fn res0(gen: &Path) -> String {
    std::fs::read_to_string(gen.join("Res0.c")).unwrap()
}

/// matiec's C has a dispatch site per task, instrumented after it writes
/// it; iecf writes the marker itself.
#[test]
fn test_matiec_every_dispatch_site_is_instrumented() {
    let Some((_tmp, gen)) = iec2c(TWO_TASKS) else {
        return;
    };
    let tasks = parse_tasks(&gen).unwrap();
    assert_eq!(
        tasks.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(),
        ["FAST", "SLOW"]
    );

    let count = instrument_task_dispatch(&gen, &tasks).unwrap();
    assert_eq!(count, 2, "both dispatch sites should carry the marker");

    let res = res0(&gen);
    assert!(res.contains("extern unsigned int wasmplc_current_task;"));
    // 1-based, in wasmplc.tasks order, and cleared after each body so the
    // marker never names a task that has already returned.
    assert!(res.contains("wasmplc_current_task = 1;"));
    assert!(res.contains("wasmplc_current_task = 2;"));
    assert_eq!(res.matches("wasmplc_current_task = 0;").count(), 2);
    // matiec's own gating is untouched - the instrumentation goes INSIDE
    // the existing `if (TASK)` blocks, it does not replace them.
    assert!(res.contains("FAST = !(tick %"));
    assert!(res.contains("FAST_P_body__(&INST0);"));
}

/// Naming the wrong task is worse than naming none.
#[test]
fn test_matiec_shared_pou_body_disables_the_marker() {
    let Some((_tmp, gen)) = iec2c(SHARED_POU) else {
        return;
    };
    let tasks = parse_tasks(&gen).unwrap();
    assert_eq!(tasks.len(), 2);
    assert_eq!(tasks[0].pou_func, tasks[1].pou_func);

    assert_eq!(instrument_task_dispatch(&gen, &tasks).unwrap(), 0);
    assert!(!res0(&gen).contains("wasmplc_current_task"));
}

/// End to end through a real build: the instrumented program still
/// compiles and keeps the export the scan engine looks up by name.
#[test]
fn test_marker_tracks_the_running_task() {
    support::for_each_compiler(&[], |compiler| {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("two.st");
        std::fs::write(&src, TWO_TASKS).unwrap();
        let out = tmp.path().join("two.wasm");
        let mut args: Vec<std::ffi::OsString> =
            vec!["st".into(), src.into(), "-o".into(), out.clone().into()];
        args.extend(compiler.flags.iter().map(Into::into));
        args.extend(["--name", "two", "--version", "0.1.0"].map(Into::into));
        let done = support::run_build(args, &compiler.environment);
        assert!(
            done.status.success(),
            "[{}] {}",
            compiler.name,
            support::said(&done)
        );
        // The export must survive the build; the scan engine looks it up by
        // name and falls back to "no task" if it is missing (which is how
        // the --wrap attempt failed silently).
        let module = std::fs::read(&out).unwrap();
        assert!(
            module
                .windows(b"current_task_offset".len())
                .any(|w| w == b"current_task_offset"),
            "[{}] the module has no current_task_offset",
            compiler.name
        );
    });
}
