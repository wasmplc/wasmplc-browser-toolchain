//! test_iecf.py, ported with its names: a module built by iecf
//! (wasmplc-core/spec/abi-revision.md §11 step 4), run by the real scan
//! engine - what test_pipeline.py checks of matiec's modules, of iecf's.
//! The same examples, the same runtime, the same ABI: no reader is told
//! which compiler built what it reads. Its direct-import parts call
//! iecf_module.generate on a hand-made table.
//!
//! Every test here is of iecf and skips, saying so, where iecf is not
//! installed (the Python's `iecf_bin` fixture).

#[path = "support/scan_run.rs"]
mod scan_run;
mod support;

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Output;

use scan_run::*;
use serde_json::{json, Value};
use support::{installed_compiler, run_build, said, toolchain_dir, Compiler};
use wasmplc_toolchain::iecf_module::{self, GenerateError};

fn generate_error(dir: &std::path::Path) -> String {
    match iecf_module::generate(dir, None, None, None) {
        Err(GenerateError::Spec(e)) => e.to_string(),
        other => panic!("expected a SpecError, got {other:?}"),
    }
}

/// The image's sizes, the task table and the hierarchical addresses come
/// from iecf's JSON, never its C; an iecf whose JSON lacks one is said to
/// be too old, rather than read wrong.
#[test]
fn test_an_iecf_without_what_the_toolchain_reads_in_its_json_is_named() {
    for missing in ["image", "tasks", "addresses"] {
        let dir = tempfile::tempdir().unwrap();
        let mut table = json!({"configuration": "c", "image": {"I": 0, "Q": 0, "M": 0},
            "tasks": [{"name": "R__T", "interval_ns": 10000000, "priority": 0}],
            "addresses": [], "symbols": [], "types": [], "access": []});
        table.as_object_mut().unwrap().remove(missing);
        std::fs::write(dir.path().join("c.symbols.json"), table.to_string()).unwrap();
        let message = generate_error(dir.path());
        assert!(
            message.contains("older than the toolchain needs"),
            "{missing}: {message}"
        );
    }
}

/// The glue finds each value by iecf's symbol table as constants in its
/// header (`<CFG>_SYM_<i>`, iecf's c-output.md §6); an iecf that does not
/// write them is said to be too old, rather than failing in the C compiler.
#[test]
fn test_an_iecf_without_its_table_as_constants_is_named() {
    let dir = tempfile::tempdir().unwrap();
    let table: Value = json!({"configuration": "c", "image": {"I": 0, "Q": 0, "M": 0},
        "tasks": [{"name": "R__T", "interval_ns": 10000000, "priority": 0}],
        "addresses": [], "access": [],
        "symbols": [{"path": "R.P.N", "type": 0, "flags": []}],
        "types": [{"name": "DINT", "kind": "elementary"}]});
    std::fs::write(dir.path().join("c.symbols.json"), table.to_string()).unwrap();
    std::fs::write(
        dir.path().join("c.h"),
        "/* c.h - an older iecf's */\n#define C_I_BYTES 0u\n",
    )
    .unwrap();
    assert!(generate_error(dir.path()).contains("older than the toolchain needs"));
}

// ---- Built by iecf, run by the scan engine ----

/// The path prefix of the examples' program instance.
const P: &str = "RES0.INSTANCE0.";

fn examples() -> PathBuf {
    toolchain_dir().join("examples")
}

/// iecf as this machine has it, or None after saying why the test skips
/// (the `iecf_bin` fixture).
fn iecf() -> Option<Compiler> {
    match installed_compiler("iecf") {
        Ok(compiler) => Some(compiler),
        Err(why) => {
            eprintln!("skipped: {why}");
            None
        }
    }
}

/// `source` built by iecf to `out` (`_run_build`).
fn run_iecf_build(compiler: &Compiler, source: &Path, out: &Path, extra: &[&str]) -> Output {
    let mut args: Vec<OsString> = vec!["st".into(), source.into(), "-o".into(), out.into()];
    args.extend(compiler.flags.iter().map(OsString::from));
    args.extend(extra.iter().map(OsString::from));
    run_build(args, &[])
}

/// `source` built, asserting it built (`_build`); a bare name is an
/// example's.
fn iecf_build(compiler: &Compiler, source: impl AsRef<Path>, out: &Path, extra: &[&str]) -> Output {
    let source = examples().join(source.as_ref());
    let output = run_iecf_build(compiler, &source, out, extra);
    assert!(output.status.success(), "{}", said(&output));
    assert!(out.exists());
    output
}

/// `body` with the one-task configuration after it, as `name` (`_text`).
fn program_text(dir: &Path, body: &str, name: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(
        &path,
        format!(
            "{body}\nCONFIGURATION Config0\n    RESOURCE Res0 ON PLC\n        \
             TASK task0(INTERVAL := T#10ms, PRIORITY := 0);\n        \
             PROGRAM instance0 WITH task0 : main;\n    END_RESOURCE\nEND_CONFIGURATION\n"
        ),
    )
    .unwrap();
    path
}

fn sym<'a>(by_path: &'a std::collections::BTreeMap<String, Value>, path: &str) -> &'a Value {
    by_path
        .get(path)
        .unwrap_or_else(|| panic!("no symbol {path}"))
}

fn cycles(n: u64) -> Value {
    json!({"cycles": n})
}

/// Located variables, read and written in the packed image in place: a
/// bit and the word it lies in are the same bytes
/// (wasmplc-core/spec/abi.md §2a).
#[test]
fn test_the_image_is_the_programs_own() {
    let Some(compiler) = iecf() else { return };
    let engine = start_engine();
    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path().join("demo_switch.wasm");
    iecf_build(
        &compiler,
        "demo_switch.st",
        &out,
        &["--name", "demo-switch", "--version", "0.1.0"],
    );
    let mut c = engine.client();
    let r = load(&mut c, "A", &out);
    assert_eq!(r["identity"]["name"], json!("demo-switch"));
    assert_eq!(r["identity"]["abi"], json!("wasmplc-2"));
    let toolchain = &r["identity"]["toolchain"];
    assert_eq!(toolchain["compiler"]["name"], json!("iecf"));
    let version = toolchain["compiler"]["version"].as_str().unwrap_or("");
    assert!(!["", "unknown"].contains(&version), "{version}");

    let by_path = symbols_by_path(&mut c, "A");
    let (di0, sp) = (
        sym(&by_path, &format!("{P}DI0")),
        sym(&by_path, &format!("{P}SP")),
    );
    let (dout0, pv) = (
        sym(&by_path, &format!("{P}DOUT0")),
        sym(&by_path, &format!("{P}PV")),
    );
    assert!(di0["flags"] == json!(["input"]) && dout0["flags"] == json!(["output"]));
    assert!(bit(di0) == Some(0) && bit(dout0) == Some(0));

    call_ok(&mut c, "activate", json!({"slot": "A", "mode": "cold"}));
    assert!(ok(&write_bool(&mut c, di0, true)));
    assert!(ok(&write_at(&mut c, sp, &777i16.to_le_bytes(), "pi")));
    call_ok(&mut c, "step", cycles(10));
    let s = snap(&mut c);
    assert_eq!(read_bool(&s.pi, dout0), 1);
    assert_eq!(i16_at(&s.pi, pv), 777);

    // A cold start leaves no output standing: the program gives these no
    // initial value, so they start at 0 (the inputs are the runtime's).
    call_ok(&mut c, "stop", Value::Null);
    call_ok(&mut c, "reset", json!({"mode": "cold"}));
    let s = snap(&mut c);
    assert_eq!(read_bool(&s.pi, dout0), 0);
    assert_eq!(i16_at(&s.pi, pv), 0);
}

#[test]
fn test_retain_survives_an_online_swap() {
    let Some(compiler) = iecf() else { return };
    let engine = start_engine();
    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path().join("demo_switch.wasm");
    iecf_build(&compiler, "demo_switch.st", &out, &[]);
    let (mut c, by_path) = loaded(&engine, &out, "AB");
    let counter = sym(&by_path, &format!("{P}SCAN_COUNTER"));
    let (di0, sp) = (
        sym(&by_path, &format!("{P}DI0")),
        sym(&by_path, &format!("{P}SP")),
    );
    assert!(counter["flags"]
        .as_array()
        .unwrap()
        .contains(&json!("retain")));

    let read_counter = |c: &mut Client| i32_at(&snap(c).retain, counter);

    call_ok(&mut c, "activate", json!({"slot": "A", "mode": "cold"}));
    assert!(ok(&write_bool(&mut c, di0, true)));
    assert!(ok(&write_at(&mut c, sp, &100i16.to_le_bytes(), "pi")));
    call_ok(&mut c, "step", cycles(200));
    assert_eq!(read_counter(&mut c), 20);
    call_ok(&mut c, "activate", json!({"slot": "B", "mode": "online"}));
    assert_eq!(read_counter(&mut c), 20);
    call_ok(&mut c, "step", cycles(50));
    assert_eq!(read_counter(&mut c), 25);
}

/// The tick is the greatest common divisor of the intervals, and each
/// task runs on the ticks its interval divides (wasmplc-core/spec/abi.md
/// §3) - and `profile` runs each by `task_run`.
#[test]
fn test_tasks_run_at_their_own_intervals() {
    let Some(compiler) = iecf() else { return };
    let engine = start_engine();
    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path().join("demo_multitask.wasm");
    iecf_build(&compiler, "demo_multitask.st", &out, &[]);
    let (mut c, by_path) = loaded(&engine, &out, "A");
    let fast = sym(&by_path, "RES0.FAST_INST.COUNTER_FAST");
    let slow = sym(&by_path, "RES0.SLOW_INST.COUNTER_SLOW");
    call_ok(&mut c, "activate", json!({"slot": "A", "mode": "cold"}));
    assert_eq!(
        c.call("status", Value::Null)["tasks"],
        json!([
            {"name": "FAST_TASK", "interval_us": 10000, "divisor": 1, "priority": 0},
            {"name": "SLOW_TASK", "interval_us": 50000, "divisor": 5, "priority": 1},
        ])
    );
    call_ok(&mut c, "step", cycles(100));
    let pi = snap(&mut c).pi;
    assert_eq!(i32_at(&pi, fast), 10);
    assert_eq!(i32_at(&pi, slow), 2);

    let r = call_ok(&mut c, "profile", cycles(100));
    let calls = |name: &str| {
        r["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == json!(name))
            .unwrap_or_else(|| panic!("no task {name}: {r}"))["calls"]
            .clone()
    };
    assert_eq!(calls("FAST_TASK"), json!(100));
    assert_eq!(calls("SLOW_TASK"), json!(20));
}

/// The aux region (wasmplc-core/spec/abi.md §5a): a TON's inputs and
/// outputs and a program's plain variable; a TIME there is 64-bit
/// nanoseconds, which iecf holds as 32-bit milliseconds - converted where
/// it is copied.
#[test]
fn test_a_function_blocks_members_and_a_local_are_watched() {
    let Some(compiler) = iecf() else { return };
    let engine = start_engine();
    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path().join("demo_fb_aux.wasm");
    iecf_build(&compiler, "demo_fb_aux.st", &out, &[]);
    let (mut c, by_path) = loaded(&engine, &out, "A");
    let start_pb = sym(&by_path, &format!("{P}START_PB"));
    let fill_in = sym(&by_path, &format!("{P}FILL_TMR.IN"));
    let fill_q = sym(&by_path, &format!("{P}FILL_TMR.Q"));
    let fill_et = sym(&by_path, &format!("{P}FILL_TMR.ET"));
    let fill_pt = sym(&by_path, &format!("{P}FILL_TMR.PT"));
    let local_counter = sym(&by_path, &format!("{P}LOCAL_COUNTER"));
    assert_eq!(fill_in["flags"], json!(["input", "aux"]));
    assert_eq!(fill_q["flags"], json!(["output", "aux"]));
    assert_eq!(local_counter["flags"], json!(["aux"]));
    assert_eq!(
        (&fill_et["type"], &fill_et["size"]),
        (&json!("TIME"), &json!(8))
    );

    call_ok(&mut c, "activate", json!({"slot": "A", "mode": "cold"}));
    assert!(ok(&write_bool(&mut c, start_pb, true)));
    call_ok(&mut c, "step", cycles(500));
    let aux = snap(&mut c).aux;
    assert_eq!(aux[offset(fill_in)], 1);
    assert_eq!(ns(&aux, fill_pt), 20_000_000_000);
    let et = ns(&aux, fill_et);
    assert!((400_000_000..=500_000_000).contains(&et), "{et}");
    assert_eq!(aux[offset(fill_q)], 0);
    assert_eq!(i16_at(&aux, local_counter), 50);

    for _ in 0..20 {
        call_ok(&mut c, "step", cycles(1000));
    }
    let aux = snap(&mut c).aux;
    assert_eq!(aux[offset(fill_q)], 1);
    assert_eq!(ns(&aux, fill_et), 20_000_000_000);
}

/// wasmplc-core/spec/abi.md §5c, through the module's write box: the
/// program acts on the value at its next scan.
#[test]
fn test_a_variable_with_no_address_takes_a_write() {
    let Some(compiler) = iecf() else { return };
    let engine = start_engine();
    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path().join("demo_setpoint.wasm");
    iecf_build(&compiler, "demo_setpoint.st", &out, &[]);
    let (mut c, by_path) = loaded(&engine, &out, "A");
    let (setpoint, hot) = (
        sym(&by_path, &format!("{P}SETPOINT")),
        sym(&by_path, &format!("{P}HOT")),
    );
    let (batches, pt) = (
        sym(&by_path, &format!("{P}BATCHES")),
        sym(&by_path, &format!("{P}TMR.PT")),
    );
    assert!(
        setpoint["flags"] == json!(["aux"])
            && batches["flags"]
                .as_array()
                .unwrap()
                .contains(&json!("retain"))
    );

    call_ok(&mut c, "activate", json!({"slot": "A", "mode": "cold"}));
    call_ok(&mut c, "step", cycles(20));
    let s = snap(&mut c);
    assert_eq!(f32_at(&s.aux, setpoint), 20.0);
    assert_eq!(s.aux[offset(hot)], 0);

    let r = c.call(
        "write",
        json!({"writes": [
            write_entry(offset(setpoint) as u64, &60.0f32.to_le_bytes(), "aux", None),
            write_entry(offset(batches) as u64, &99i32.to_le_bytes(), "retain", None),
        ]}),
    );
    assert!(ok(&r), "{r}");
    let s = snap(&mut c);
    assert_eq!(f32_at(&s.aux, setpoint), 60.0);
    assert_eq!(i32_at(&s.retain, batches), 99);
    call_ok(&mut c, "step", cycles(20));
    let s = snap(&mut c);
    assert_eq!(s.aux[offset(hot)], 1);
    assert_eq!(i32_at(&s.retain, batches), 99);

    let r = write_at(&mut c, setpoint, &[0u8; 8], "aux");
    assert!(!ok(&r));
    let r = c.call(
        "write",
        json!({"writes": [write_entry(offset(setpoint) as u64 + 1, &[0], "aux", None)]}),
    );
    assert!(!ok(&r));
    // A TIME is written as the ABI has it, 64-bit nanoseconds.
    let r = write_at(&mut c, pt, &3_000_000_000i64.to_le_bytes(), "aux");
    assert!(ok(&r), "{r}");
    assert_eq!(ns(&snap(&mut c).aux, pt), 3_000_000_000);
}

/// iecf's JSON gives a subrange's limits (its docs/c-output.md §6), and
/// the glue keeps a value written from outside within them, as iecf
/// clamps the program's own stores: the program never sees a value its
/// type forbids.
#[test]
fn test_a_subrange_written_from_outside_stays_within_its_limits() {
    let Some(compiler) = iecf() else { return };
    let engine = start_engine();
    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path().join("sub.wasm");
    let source = program_text(
        tmp.path(),
        "PROGRAM main\n\
         VAR pct : INT (0..100) := 50; neg : SINT (-5..5); u : UINT (10..20) := 10; seen : INT; END_VAR\n\
         VAR RETAIN kept : INT (0..9) := 3; END_VAR\n\
         seen := pct;\n\
         END_PROGRAM\n",
        "prog.st",
    );
    iecf_build(&compiler, &source, &out, &[]);
    let (mut c, by_path) = loaded(&engine, &out, "A");
    let [pct, neg, u, seen, kept] =
        ["PCT", "NEG", "U", "SEEN", "KEPT"].map(|n| sym(&by_path, &format!("{P}{n}")).clone());
    call_ok(&mut c, "activate", json!({"slot": "A", "mode": "cold"}));

    let write = |c: &mut Client, symbol: &Value, raw: &[u8], region: &str| {
        let r = write_at(c, symbol, raw, region);
        assert!(ok(&r), "{r}");
    };

    write(&mut c, &pct, &500i16.to_le_bytes(), "aux");
    write(&mut c, &neg, &100i8.to_le_bytes(), "aux");
    write(&mut c, &u, &3u16.to_le_bytes(), "aux");
    write(&mut c, &kept, &42i16.to_le_bytes(), "retain");
    let s = snap(&mut c);
    assert_eq!(i16_at(&s.aux, &pct), 100);
    assert_eq!(i8_at(&s.aux, &neg), 5);
    assert_eq!(u16_at(&s.aux, &u), 10);
    assert_eq!(i16_at(&s.retain, &kept), 9);
    call_ok(&mut c, "step", cycles(20));
    assert_eq!(i16_at(&snap(&mut c).aux, &seen), 100);

    write(&mut c, &pct, &(-7i16).to_le_bytes(), "aux");
    write(&mut c, &neg, &(-100i8).to_le_bytes(), "aux");
    assert_eq!(i16_at(&snap(&mut c).aux, &pct), 0);
    assert_eq!(i8_at(&snap(&mut c).aux, &neg), -5);
    write(&mut c, &pct, &42i16.to_le_bytes(), "aux");
    assert_eq!(i16_at(&snap(&mut c).aux, &pct), 42);
}

/// `--iecf-extension` (`[toolchain] iecf_extensions`,
/// WASMPLC_IECF_EXTENSIONS): iecf's extensions for every build, `codesys`
/// every one code written for CODESYS and TwinCAT uses. None by default.
#[test]
fn test_iecf_extensions_are_switched_on_by_the_setting() {
    let Some(compiler) = iecf() else { return };
    let tmp = tempfile::tempdir().unwrap();
    let source = program_text(
        tmp.path(),
        "PROGRAM main\nVAR s : STRING(10); END_VAR\ns := 'a';\nEND_PROGRAM\n",
        "prog.st",
    );
    let refused = run_iecf_build(&compiler, &source, &tmp.path().join("off.wasm"), &[]);
    assert!(
        !refused.status.success() && said(&refused).contains("--extension string-parentheses"),
        "{}",
        said(&refused)
    );
    iecf_build(
        &compiler,
        &source,
        &tmp.path().join("on.wasm"),
        &["--iecf-extension", "codesys"],
    );

    let toolchain = |extra: &[&str]| {
        let mut args: Vec<OsString> = vec!["toolchain".into()];
        args.extend(compiler.flags.iter().map(OsString::from));
        args.extend(extra.iter().map(OsString::from));
        run_build(args, &[])
    };
    let info = toolchain(&["--iecf-extension", "codesys"]);
    assert!(
        info.status.success(),
        "{}",
        String::from_utf8_lossy(&info.stderr)
    );
    let parsed: Value = serde_json::from_slice(&info.stdout).unwrap();
    assert_eq!(parsed["extensions"], json!(["codesys"]));
    let bad = toolchain(&["--iecf-extension", "nosuch"]);
    let stderr = String::from_utf8_lossy(&bad.stderr);
    assert!(
        !bad.status.success() && stderr.contains("iecf has no extension 'nosuch'"),
        "{stderr}"
    );
}

/// TIME, TOD, DT and DATE as 64-bit nanoseconds and a STRING zero-ended
/// (wasmplc-core/spec/abi.md §6), in the aux and the retain region, and
/// carried across an online change.
#[test]
fn test_times_and_strings_are_the_abis_bytes() {
    let Some(compiler) = iecf() else { return };
    let engine = start_engine();
    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path().join("demo_time_types.wasm");
    iecf_build(&compiler, "demo_time_types.st", &out, &[]);
    let (mut c, by_path) = loaded(&engine, &out, "AB");
    let by: std::collections::BTreeMap<String, Value> = by_path
        .iter()
        .map(|(path, s)| (path.rsplit('.').next().unwrap().to_owned(), s.clone()))
        .collect();
    let b = |name: &str| by.get(name).unwrap_or_else(|| panic!("no {name}"));
    for (name, kind) in [
        ("ELAPSED", "TIME"),
        ("SHIFT_START", "TOD"),
        ("STAMP", "DT"),
        ("TODAY", "DATE"),
    ] {
        assert_eq!(
            (&b(name)["type"], &b(name)["size"]),
            (&json!(kind), &json!(8)),
            "{name}"
        );
    }
    assert_eq!(b("NOTE")["type"], json!("STRING"));

    call_ok(&mut c, "activate", json!({"slot": "A", "mode": "cold"}));
    call_ok(&mut c, "step", cycles(30));
    let s = snap(&mut c);
    let (aux, retain) = (&s.aux, &s.retain);
    let ticks = i32_at(retain, b("TICKS")) as i64;
    assert_eq!(ticks, 3);
    let elapsed = 1_500_000_000 + ticks * 10_000_000;
    let second: i64 = 1_000_000_000;
    assert_eq!(ns(aux, b("ELAPSED")), elapsed);
    assert_eq!(ns(aux, b("HALF")), elapsed.div_euclid(2));
    assert_eq!(ns(aux, b("GAP")), elapsed - 500_000_000);
    assert_eq!(
        ns(aux, b("SHIFT_START")),
        (14 * 3600 + 30 * 60 + 15 + ticks) * second + 250_000_000
    );
    assert_eq!(
        ns(aux, b("STAMP")),
        (20730 * 86400 + 52215 + ticks) * second
    );
    assert_eq!(ns(aux, b("TODAY")), 20730 * 86400 * second);
    assert_eq!(ns(retain, b("HOLD")), 5 * second);
    assert_eq!(string(retain, b("NOTE")), "kept");
    assert_eq!(ns(retain, b("SINCE")), 10957 * 86400 * second);

    call_ok(&mut c, "activate", json!({"slot": "B", "mode": "online"}));
    call_ok(&mut c, "step", cycles(10));
    let retain = snap(&mut c).retain;
    assert_eq!(i32_at(&retain, b("TICKS")) as i64, ticks + 1);
    assert_eq!(string(&retain, b("NOTE")), "kept");
    assert_eq!(ns(&retain, b("HOLD")), 5 * second);
}

#[test]
fn test_strings_run() {
    let Some(compiler) = iecf() else { return };
    let engine = start_engine();
    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path().join("demo_string.wasm");
    let result = iecf_build(&compiler, "demo_string.st", &out, &[]);
    assert!(!String::from_utf8_lossy(&result.stderr).contains("not watchable"));
    let (mut c, by_path) = loaded(&engine, &out, "A");
    let message = sym(&by_path, &format!("{P}MESSAGE"));
    assert!(message["type"] == json!("STRING") && message["flags"] == json!(["aux"]));
    call_ok(&mut c, "activate", json!({"slot": "A", "mode": "cold"}));
    call_ok(&mut c, "step", cycles(20));
    let aux = snap(&mut c).aux;
    assert_eq!(string(&aux, message), "hello world");
    assert_eq!(i16_at(&aux, sym(&by_path, &format!("{P}MSG_LEN"))), 11);
    assert_eq!(aux[offset(sym(&by_path, &format!("{P}SAME")))], 1);
    assert_eq!(aux[offset(sym(&by_path, &format!("{P}BEFORE")))], 1);
    // A written string is the variable's own length at most, and ended.
    let size = message["size"].as_u64().unwrap() as usize;
    let mut text = b"written".to_vec();
    text.resize(size, 0);
    let r = write_at(&mut c, sym(&by_path, &format!("{P}GREETING")), &text, "aux");
    assert!(ok(&r), "{r}");
    call_ok(&mut c, "step", cycles(10));
    assert_eq!(string(&snap(&mut c).aux, message), "written world");
}

/// wasmplc-core/spec/abi.md §5: matched variables carried, added ones at
/// their initial values, removed ones dropped - through retain_backup and
/// retain_restore.
#[test]
fn test_a_changed_retain_layout_is_migrated_by_path() {
    let Some(compiler) = iecf() else { return };
    let engine = start_engine();
    let tmp = tempfile::tempdir().unwrap();
    let (v1, v2) = (tmp.path().join("v1.wasm"), tmp.path().join("v2.wasm"));
    iecf_build(&compiler, "demo_retain_v1.st", &v1, &[]);
    iecf_build(&compiler, "demo_retain_v2.st", &v2, &[]);
    let mut c = engine.client();
    load(&mut c, "A", &v1);
    load(&mut c, "B", &v2);
    let a = symbols_by_path(&mut c, "A");
    let b = symbols_by_path(&mut c, "B");

    call_ok(&mut c, "activate", json!({"slot": "A", "mode": "cold"}));
    call_ok(&mut c, "step", cycles(200));
    assert_eq!(
        i32_at(&snap(&mut c).retain, sym(&a, &format!("{P}SCAN_COUNTER"))),
        20
    );
    let r = call_ok(&mut c, "activate", json!({"slot": "B", "mode": "online"}));
    let rep = &r["retain"];
    assert_eq!(rep["migrated"], json!(true));
    assert!(rep["carried"]
        .as_array()
        .unwrap()
        .contains(&json!(format!("{P}SCAN_COUNTER"))));
    let added: std::collections::BTreeSet<&str> = rep["added"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    let (lead, added_path) = (format!("{P}LEAD"), format!("{P}ADDED"));
    assert_eq!(
        added,
        [lead.as_str(), added_path.as_str()].into_iter().collect()
    );
    assert_eq!(rep["dropped"], json!([format!("{P}KEEP")]));
    let retain = snap(&mut c).retain;
    assert_eq!(i32_at(&retain, sym(&b, &format!("{P}SCAN_COUNTER"))), 20);
    assert_eq!(i16_at(&retain, sym(&b, &lead)), 99);
    assert_eq!(i16_at(&retain, sym(&b, &added_path)), 42);
    call_ok(&mut c, "step", cycles(50));
    assert_eq!(
        i32_at(&snap(&mut c).retain, sym(&b, &format!("{P}SCAN_COUNTER"))),
        25
    );
}

const AGGREGATES: &str = "
TYPE
  color : (RED, GREEN, BLUE);
  pt : STRUCT x : INT; t : TIME; c : color; END_STRUCT;
END_TYPE
FUNCTION_BLOCK inner
VAR_INPUT a : INT; END_VAR
VAR_OUTPUT q : BOOL; END_VAR
VAR hid : DINT; END_VAR
q := a > 0; hid := hid + 1;
END_FUNCTION_BLOCK
FUNCTION_BLOCK outer
VAR_INPUT en : BOOL; END_VAR
VAR i1 : inner; END_VAR
i1(a := 1);
END_FUNCTION_BLOCK
PROGRAM main
VAR o : outer; g : ARRAY[1..2, 0..1] OF pt; light : color; s : STRING[10]; n : INT; END_VAR
VAR RETAIN kept : ARRAY[0..2] OF DINT; END_VAR
VAR CONSTANT k : INT := 3; END_VAR
o(en := TRUE);
n := n + 1;
g[2, 1].x := n;
g[1, 0].t := T#250ms;
g[2, 0].c := BLUE;
light := GREEN;
s := 'abc';
kept[1] := kept[1] + k;
END_PROGRAM
";

/// The flat list (wasmplc-core/spec/abi.md §4, §6), from iecf's table of
/// types and not from the program text: an element by its IEC index, a
/// structure's field, a block inside a block, an enumeration as its base
/// integer with its names, a STRING[n] its n + 1 bytes.
#[test]
fn test_arrays_structures_blocks_and_enumerations_are_symbols() {
    let Some(compiler) = iecf() else { return };
    let engine = start_engine();
    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path().join("agg.wasm");
    iecf_build(
        &compiler,
        program_text(tmp.path(), AGGREGATES, "prog.st"),
        &out,
        &[],
    );
    let (mut c, by_path) = loaded(&engine, &out, "AB");
    let s_ = |p: &str| sym(&by_path, &format!("{P}{p}"));
    assert_eq!(
        s_("G[2,1].X")["of"],
        json!({"path": format!("{P}G"), "type": "ARRAY [1..2, 0..1] OF PT"})
    );
    assert_eq!(s_("O.EN")["flags"], json!(["input", "aux"]));
    assert_eq!(s_("O.I1.Q")["flags"], json!(["output", "aux"]));
    assert_eq!(s_("O.I1.HID")["flags"], json!(["aux"]));
    let light = s_("LIGHT");
    assert!(
        light["type"] == json!("INT")
            && light["values"] == json!([["RED", 0], ["GREEN", 1], ["BLUE", 2]])
    );
    assert_eq!(
        (&s_("S")["type"], &s_("S")["size"]),
        (&json!("STRING"), &json!(11))
    );
    assert_eq!(s_("KEPT[1]")["flags"], json!(["retain"]));
    assert_eq!(s_("K")["flags"], json!(["aux"])); // a CONSTANT is read as any variable

    call_ok(&mut c, "activate", json!({"slot": "A", "mode": "cold"}));
    call_ok(&mut c, "step", cycles(50));
    let s = snap(&mut c);
    let (aux, retain) = (&s.aux, &s.retain);
    assert_eq!(i16_at(aux, s_("G[2,1].X")), 5);
    assert_eq!(i16_at(aux, s_("G[1,1].X")), 0);
    assert_eq!(ns(aux, s_("G[1,0].T")), 250_000_000);
    assert_eq!(i16_at(aux, s_("G[2,0].C")), 2);
    assert_eq!(i16_at(aux, light), 1);
    assert_eq!(string(aux, s_("S")), "abc");
    assert_eq!(aux[offset(s_("O.I1.Q"))], 1);
    assert_eq!(i32_at(aux, s_("O.I1.HID")), 5);
    assert_eq!(i32_at(retain, s_("KEPT[1]")), 15);

    call_ok(&mut c, "activate", json!({"slot": "B", "mode": "online"}));
    call_ok(&mut c, "step", cycles(10));
    let s = snap(&mut c);
    assert_eq!(i32_at(&s.retain, s_("KEPT[1]")), 18);
    // What is not RETAIN starts anew, as IEC 61131-3 6.5.6 has a warm start.
    assert_eq!(i16_at(&s.aux, s_("N")), 1);
}

const RUNS: &str = "TYPE rec : STRUCT a : DINT; t : TIME; t2 : TIME; s : STRING[5]; b : BOOL; d : DATE; r : REAL; END_STRUCT; END_TYPE
PROGRAM main
VAR
    i : INT;
    n : DINT;
    arr : ARRAY[1..20] OF DINT;
    recs : ARRAY[1..3] OF rec;
    after : DINT;
END_VAR
VAR RETAIN
    kept : ARRAY[0..4] OF INT;
    held : rec;
END_VAR
n := n + 1;
FOR i := 1 TO 20 DO
    arr[i] := n * i;
END_FOR;
FOR i := 1 TO 3 DO
    recs[i].a := n + i;
    recs[i].t := T#1ms * (n + i);
    recs[i].t2 := recs[i].t + T#1s;
    recs[i].s := 'ab';
    recs[i].b := i MOD 2 = 0;
    recs[i].d := D#2026-11-18;
    recs[i].r := DINT_TO_REAL(n) * 0.5;
END_FOR;
after := -n;
FOR i := 0 TO 4 DO
    kept[i] := DINT_TO_INT(n) + i;
END_FOR;
held := recs[2];
END_PROGRAM
";

/// D#2026-11-18, IEC's nanoseconds since 1970.
const NOV_18: i64 = 20775 * 86400 * 1_000_000_000;

/// The glue copies the values out after each scan in runs - leaves laid
/// out alike on both sides as one block - and converts the times after
/// them: each value, changed every scan, is where its symbol says, in the
/// aux region and the retain region.
#[test]
fn test_every_value_reaches_its_region_each_scan() {
    let Some(compiler) = iecf() else { return };
    let engine = start_engine();
    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path().join("runs.wasm");
    iecf_build(
        &compiler,
        program_text(tmp.path(), RUNS, "prog.st"),
        &out,
        &[],
    );
    let (mut c, by_path) = loaded(&engine, &out, "A");
    call_ok(&mut c, "activate", json!({"slot": "A", "mode": "cold"}));

    let s_ = |p: &str| sym(&by_path, &format!("{P}{p}"));
    let dint = |region: &[u8], path: &str| i32_at(region, s_(path)) as i64;
    // `path`'s fields, as the program set those of recs[k].
    let rec = |region: &[u8], path: &str, k: i64| {
        (
            dint(region, &format!("{path}.A")) - k,
            ns(region, s_(&format!("{path}.T"))).div_euclid(1_000_000) - k,
            ns(region, s_(&format!("{path}.T2"))) - ns(region, s_(&format!("{path}.T"))),
            string(region, s_(&format!("{path}.S"))),
            region[offset(s_(&format!("{path}.B")))],
            ns(region, s_(&format!("{path}.D"))),
            f32_at(region, s_(&format!("{path}.R"))) as f64,
        )
    };

    for _ in 0..2 {
        call_ok(&mut c, "step", cycles(40));
        let s = snap(&mut c);
        let (aux, retain) = (&s.aux, &s.retain);
        let n = dint(aux, "N");
        assert!(n > 0);
        assert_eq!(
            (1..=20)
                .map(|k| dint(aux, &format!("ARR[{k}]")))
                .collect::<Vec<_>>(),
            (1..=20).map(|k| n * k).collect::<Vec<_>>()
        );
        for k in 1..=3i64 {
            assert_eq!(
                rec(aux, &format!("RECS[{k}]"), k),
                (
                    n,
                    n,
                    1_000_000_000,
                    "ab".to_owned(),
                    u8::from(k % 2 == 0),
                    NOV_18,
                    n as f64 * 0.5
                )
            );
        }
        assert_eq!(dint(aux, "AFTER"), -n);
        let kept: Vec<i64> = (0..5)
            .map(|k| i16_at(retain, s_(&format!("KEPT[{k}]"))) as i64)
            .collect();
        assert_eq!(kept, (0..5).map(|k| n + k).collect::<Vec<_>>());
        assert_eq!(
            rec(retain, "HELD", 2),
            (
                n,
                n,
                1_000_000_000,
                "ab".to_owned(),
                1,
                NOV_18,
                n as f64 * 0.5
            )
        );
    }
}

/// What makes the copy after each scan one block (iecf_module,
/// _place_variable): a variable's values lie in the region as iecf's C
/// has them, a time leaving a hole of its 32 bits, and its times - the
/// ABI's 64 bits - come after its other values.
#[test]
fn test_a_variable_lies_in_its_region_as_iecf_has_it() {
    let Some(compiler) = iecf() else { return };
    let engine = start_engine();
    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path().join("runs.wasm");
    iecf_build(
        &compiler,
        program_text(tmp.path(), RUNS, "prog.st"),
        &out,
        &[],
    );
    let (_c, by_path) = loaded(&engine, &out, "A");
    let at = |path: &str| offset(sym(&by_path, &format!("{P}{path}")));

    // rec in C: a 0, t 4, t2 8, s 12 (6 bytes), b 18, d 20, r 24 - 28 bytes.
    let first = at("RECS[1].A");
    for k in 1..=3 {
        let base = first + 28 * (k - 1);
        let got: Vec<usize> = ["A", "S", "B", "R"]
            .iter()
            .map(|f| at(&format!("RECS[{k}].{f}")) - base)
            .collect();
        assert_eq!(got, [0, 12, 18, 24]);
    }
    let mut times: Vec<usize> = (1..=3)
        .flat_map(|k| ["T", "T2", "D"].map(|f| at(&format!("RECS[{k}].{f}"))))
        .collect();
    times.sort();
    assert!(times[0] >= first + 28 * 3);
    assert_eq!(times, (0..9).map(|i| times[0] + 8 * i).collect::<Vec<_>>());
    assert!(at("AFTER") > *times.last().unwrap());
}

/// iecf checks a division before it divides: the task stops, the module
/// traps, and the runtime has the reason - the POU and the line.
#[test]
fn test_a_fault_stops_the_program_and_says_where() {
    let Some(compiler) = iecf() else { return };
    let engine = start_engine();
    let tmp = tempfile::tempdir().unwrap();
    let source = program_text(
        tmp.path(),
        "PROGRAM main\nVAR d AT %MW0 : INT; END_VAR\nVAR q : INT; END_VAR\nq := 100 / d;\nEND_PROGRAM\n",
        "prog.st",
    );
    let out = tmp.path().join("fault.wasm");
    iecf_build(&compiler, &source, &out, &[]);
    let (mut c, by_path) = loaded(&engine, &out, "A");
    let d = sym(&by_path, &format!("{P}D"));
    call_ok(&mut c, "activate", json!({"slot": "A", "mode": "cold"}));
    assert!(ok(&write_at(&mut c, d, &4i16.to_le_bytes(), "pi")));
    call_ok(&mut c, "step", cycles(10));
    assert_eq!(
        i16_at(&snap(&mut c).aux, sym(&by_path, &format!("{P}Q"))),
        25
    );
    assert!(ok(&write_at(&mut c, d, &0i16.to_le_bytes(), "pi")));
    let r = c.call("step", cycles(10));
    let st = c.call("status", Value::Null);
    let text = format!("{r}{st}");
    assert!(text.contains("division by zero in MAIN, line 4"), "{text}");
}

/// The front is shared (wasmplc-core/spec/abi-revision.md §11): the I/O
/// channels and globals.gvl reach iecf as they reach matiec, and a global
/// of the configuration is named by its name alone.
#[test]
fn test_io_map_and_globals_file_are_spliced_for_iecf_too() {
    let Some(compiler) = iecf() else { return };
    let engine = start_engine();
    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path().join("demo_io.wasm");
    let io_map = examples().join("demo_io_map.json");
    iecf_build(
        &compiler,
        "demo_io.st",
        &out,
        &["--io-map", io_map.to_str().unwrap()],
    );
    let (mut c, by_path) = loaded(&engine, &out, "A");
    let (pin3, pin4) = (
        sym(&by_path, "PCF8574_20_PIN3"),
        sym(&by_path, "PCF8574_20_PIN4"),
    );
    assert!(by_path.contains_key("GPIO0_5") && bit(pin3).is_some());
    call_ok(&mut c, "activate", json!({"slot": "A", "mode": "cold"}));
    assert!(ok(&write_bool(&mut c, pin3, true)));
    call_ok(&mut c, "step", cycles(10));
    assert_eq!(read_bool(&snap(&mut c).pi, pin4), 1);
    call_ok(&mut c, "stop", Value::Null);
}

#[test]
fn test_an_error_names_the_users_file_and_line() {
    let Some(compiler) = iecf() else { return };
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("myprog.st");
    std::fs::write(
        &source,
        "PROGRAM Main\n\
         VAR seen : BOOL; END_VAR\n\
         seen := START_BUTTON;\n\
         seen := AND TRUE;\n\
         END_PROGRAM\n\n\
         CONFIGURATION Config0\n    RESOURCE Res0 ON PLC\n        \
         TASK task0(INTERVAL := T#10ms, PRIORITY := 0);\n        \
         PROGRAM instance0 WITH task0 : Main;\n    END_RESOURCE\nEND_CONFIGURATION\n",
    )
    .unwrap();
    let io_map = tmp.path().join("io_map.json");
    std::fs::write(
        &io_map,
        "{\"version\": 0,\n \
         \"buses\": [{\"name\": \"gpio0\", \"kind\": \"gpio\", \"params\": {\"chip\": \"/dev/gpiochip0\"}}],\n \
         \"channels\": [{\"owner\": \"gpio0\", \"channel\": \"5\", \"direction\": \"input\",\n               \
         \"at\": \"%IX0.5\", \"label\": \"START_BUTTON\"}]}\n",
    )
    .unwrap();
    let result = run_iecf_build(
        &compiler,
        &source,
        &tmp.path().join("out.wasm"),
        &["--io-map", io_map.to_str().unwrap()],
    );
    assert!(!result.status.success());
    let out = said(&result);
    assert!(out.contains(&format!("{}:4:", source.display())), "{out}");
    assert!(!out.contains("project_gen.st"));
}

/// SINGLE tasks, and Python tasks with iecf
/// (wasmplc-core/spec/abi-revision.md D6).
#[test]
fn test_what_is_not_built_yet_is_refused_by_name() {
    let Some(compiler) = iecf() else { return };
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("single.st");
    std::fs::write(
        &source,
        "PROGRAM main\nVAR n : INT; END_VAR\nn := n + 1;\nEND_PROGRAM\n\
         CONFIGURATION c\nVAR_GLOBAL go : BOOL; END_VAR\nRESOURCE r ON PLC\n\
         TASK t(SINGLE := go, PRIORITY := 0);\nPROGRAM p WITH t : main;\n\
         END_RESOURCE\nEND_CONFIGURATION\n",
    )
    .unwrap();
    let result = run_iecf_build(&compiler, &source, &tmp.path().join("out.wasm"), &[]);
    assert!(!result.status.success());
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(stderr.contains("SINGLE is not supported yet"), "{stderr}");
}

/// iecf lists each step and action of an SFC (IDLE.X, IDLE.T): symbols to
/// watch. Their state is the chart's to move, so a write is refused
/// (wasmplc-core/spec/abi.md §5c).
#[test]
fn test_a_charts_steps_are_watched_and_not_written() {
    let Some(compiler) = iecf() else { return };
    let engine = start_engine();
    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path().join("demo_sfc.wasm");
    iecf_build(&compiler, "demo_sfc.st", &out, &[]);
    let (mut c, by_path) = loaded(&engine, &out, "A");
    let (idle, active) = (
        sym(&by_path, &format!("{P}IDLE.X")),
        sym(&by_path, &format!("{P}ACTIVE.X")),
    );
    call_ok(&mut c, "activate", json!({"slot": "A", "mode": "cold"}));
    call_ok(&mut c, "step", cycles(10));
    let aux = snap(&mut c).aux;
    assert_eq!((aux[offset(idle)], aux[offset(active)]), (1, 0));
    let r = write_at(&mut c, active, &[1], "aux");
    assert!(!ok(&r), "{r}");
    assert!(ok(&write_bool(
        &mut c,
        sym(&by_path, &format!("{P}START")),
        true
    )));
    call_ok(&mut c, "step", cycles(20));
    let aux = snap(&mut c).aux;
    assert_eq!((aux[offset(idle)], aux[offset(active)]), (0, 1));
}

#[test]
fn test_sfc_manual_mode_without_a_chart() {
    let Some(compiler) = iecf() else { return };
    let engine = start_engine();
    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path().join("demo_switch.wasm");
    iecf_build(&compiler, "demo_switch.st", &out, &[]);
    let (mut c, _) = loaded(&engine, &out, "A");
    call_ok(&mut c, "activate", json!({"slot": "A", "mode": "cold"}));
    assert_eq!(
        c.call("status", Value::Null)["sfc"],
        json!({"steps": 0, "manual": false, "edges": false})
    );
    let r = c.call("sfc", json!({"manual": true}));
    assert!(
        !ok(&r) && r["error"]["code"] == json!("NOT_SUPPORTED"),
        "{r}"
    );
}

/// Declared at, or written in a body: iecf's JSON lists it, and the build
/// says which (wasmplc-core/spec/abi.md §2a).
#[test]
fn test_a_hierarchical_address_is_refused_by_name() {
    let Some(compiler) = iecf() else { return };
    for use_ in [
        "VAR rack AT %IW2.5.7.1 : INT; END_VAR\nn := rack;",
        "VAR w AT %QW0 : WORD; END_VAR\nw := %IW2.5.7.1;",
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("hier.st");
        std::fs::write(
            &source,
            format!(
                "PROGRAM main\nVAR n : INT; END_VAR\n{use_}\nEND_PROGRAM\n\
                 CONFIGURATION c\nRESOURCE r ON PLC\n\
                 TASK t(INTERVAL := T#10ms, PRIORITY := 0);\nPROGRAM p WITH t : main;\n\
                 END_RESOURCE\nEND_CONFIGURATION\n"
            ),
        )
        .unwrap();
        let result = run_iecf_build(&compiler, &source, &tmp.path().join("out.wasm"), &[]);
        assert!(!result.status.success(), "{use_}");
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert!(
            stderr.contains("hierarchical address (%IW2.5.7.1)"),
            "{use_}: {stderr}"
        );
    }
}

/// A `*` variable whose address the build fixes - VAR_CONFIG gives it
/// one, or the compiler placed it (iecf's auto-addresses) - is a located
/// variable at that address (wasmplc-core/spec/abi.md §2a, §4): watched
/// and written in the image, a placed one flagged `placed`.
#[test]
fn test_a_star_address_the_build_fixes_is_in_the_image() {
    let Some(compiler) = iecf() else { return };
    let engine = start_engine();
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("star.st");
    std::fs::write(
        &source,
        "FUNCTION_BLOCK lamp\nVAR coil AT %Q* : INT; END_VAR\ncoil := coil + 1;\nEND_FUNCTION_BLOCK\n\
         PROGRAM main\nVAR l : lamp; END_VAR\nVAR count AT %M* : INT; END_VAR\n\
         VAR_EXTERNAL g : INT; END_VAR\nl();\ncount := count + 2;\ng := g + 5;\nEND_PROGRAM\n\
         CONFIGURATION Config0\nVAR_GLOBAL g AT %M* : INT; END_VAR\nRESOURCE Res0 ON PLC\n\
         TASK task0(INTERVAL := T#10ms, PRIORITY := 0);\nPROGRAM instance0 WITH task0 : main;\n\
         END_RESOURCE\nVAR_CONFIG\nRes0.instance0.l.coil AT %QW2 : INT;\n\
         Res0.instance0.count AT %MW4 : INT;\nEND_VAR\nEND_CONFIGURATION\n",
    )
    .unwrap();
    let out = tmp.path().join("star.wasm");
    iecf_build(
        &compiler,
        &source,
        &out,
        &["--iecf-extension", "auto-addresses"],
    );
    let (mut c, by_path) = loaded(&engine, &out, "A");
    let (coil, count, g) = (
        sym(&by_path, &format!("{P}L.COIL")),
        sym(&by_path, &format!("{P}COUNT")),
        sym(&by_path, "G"),
    );
    // No %I: Q is bytes 0 to 3 of the image, M from 4 - VAR_CONFIG's at
    // its address, the placed one after %MW4, at %MW6.
    assert_eq!((offset(coil), &coil["flags"]), (2, &json!(["output"])));
    assert_eq!((offset(count), &count["flags"]), (4 + 4, &json!([])));
    assert_eq!((offset(g), &g["flags"]), (4 + 6, &json!(["placed"])));
    call_ok(&mut c, "activate", json!({"slot": "A", "mode": "cold"}));
    call_ok(&mut c, "step", cycles(30));
    let pi = snap(&mut c).pi;
    let (runs, two, five) = (i16_at(&pi, coil), i16_at(&pi, count), i16_at(&pi, g));
    assert!(
        runs >= 1 && (two, five) == (2 * runs, 5 * runs),
        "{:?}",
        (runs, two, five)
    );
}

/// A block's `AT %I*`/`%Q*` member reaches an io_map channel by
/// VAR_CONFIG giving it the channel's address (Ed.3 6.5.5.4): two located
/// variables at one address, the channel's global and the member, one
/// place in the image - no link in io_map.json needed.
#[test]
fn test_a_star_member_var_config_puts_on_a_channel_is_driven_by_it() {
    let Some(compiler) = iecf() else { return };
    let engine = start_engine();
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("relay.st");
    std::fs::write(
        &source,
        "FUNCTION_BLOCK relay\nVAR start AT %I* : BOOL; END_VAR\nVAR coil AT %Q* : BOOL; END_VAR\n\
         coil := start;\nEND_FUNCTION_BLOCK\n\
         PROGRAM main\nVAR r : relay; END_VAR\nr();\nEND_PROGRAM\n\
         CONFIGURATION Config0\nRESOURCE Res0 ON PLC\n\
         TASK task0(INTERVAL := T#10ms, PRIORITY := 0);\nPROGRAM instance0 WITH task0 : main;\n\
         END_RESOURCE\nVAR_CONFIG\nRes0.instance0.r.start AT %IX1.3 : BOOL;\n\
         Res0.instance0.r.coil AT %QX0.4 : BOOL;\nEND_VAR\nEND_CONFIGURATION\n",
    )
    .unwrap();
    let out = tmp.path().join("relay.wasm");
    let io_map = examples().join("demo_io_map.json");
    iecf_build(
        &compiler,
        &source,
        &out,
        &["--io-map", io_map.to_str().unwrap()],
    );
    let (mut c, by_path) = loaded(&engine, &out, "A");
    let (pin3, pin4) = (
        sym(&by_path, "PCF8574_20_PIN3"),
        sym(&by_path, "PCF8574_20_PIN4"),
    );
    let (start, coil) = (
        sym(&by_path, &format!("{P}R.START")),
        sym(&by_path, &format!("{P}R.COIL")),
    );
    let place = |s: &Value| (offset(s), bit(s), s["flags"].clone());
    assert!(
        place(start) == place(pin3) && place(coil) == place(pin4),
        "{start} {pin3} {coil} {pin4}"
    );
    call_ok(&mut c, "activate", json!({"slot": "A", "mode": "cold"}));
    for value in [true, false] {
        assert!(ok(&write_bool(&mut c, pin3, value)));
        call_ok(&mut c, "step", cycles(10));
        assert_eq!(read_bool(&snap(&mut c).pi, pin4), u8::from(value));
    }
    call_ok(&mut c, "stop", Value::Null);
}

/// A REAL's SIN, EXP, ... in single precision (build: iecf's
/// IECF_REAL_FLOAT_MATH, wasmplc-toolchain/modkit/libm's float functions), on
/// the real scan engine: each within one unit in the last place of a REAL
/// of the host's double-precision libm (CPython's math in the Python),
/// rounded to REAL; the exact cases exact. An LREAL's stays double,
/// within one of a double.
#[test]
fn test_a_reals_functions_are_single_precision_and_answer_right() {
    let Some(compiler) = iecf() else { return };
    let engine = start_engine();
    let tmp = tempfile::tempdir().unwrap();
    let names: [(&str, &str, f64); 16] = [
        ("R_SQRT", "SQRT(2.0)", 2.0f64.sqrt()),
        ("R_SIN", "SIN(1.0)", 1.0f64.sin()),
        ("R_COS", "COS(1.0)", 1.0f64.cos()),
        ("R_TAN", "TAN(1.0)", 1.0f64.tan()),
        ("R_SINB", "SIN(1000.0)", 1000.0f64.sin()),
        ("R_COSN", "COS(-7.5)", (-7.5f64).cos()),
        ("R_ASIN", "ASIN(0.5)", 0.5f64.asin()),
        ("R_ACOS", "ACOS(0.5)", 0.5f64.acos()),
        ("R_ACOSM", "ACOS(-1.0)", (-1.0f64).acos()),
        ("R_ATAN", "ATAN(1.0)", 1.0f64.atan()),
        ("R_ATAN2", "ATAN2(1.0, -2.0)", 1.0f64.atan2(-2.0)),
        ("R_EXP", "EXP(1.0)", 1.0f64.exp()),
        ("R_LN", "LN(10.0)", 10.0f64.ln()),
        ("R_LOG", "LOG(1000.0)", 3.0),
        ("R_EXPT", "EXPT(2.0, 10)", 1024.0),
        ("R_POW", "1.5 ** 2.5", 1.5f64.powf(2.5)),
    ];
    // From a variable, so the run works it out, not iecf (whose constants
    // are left to the run anyway).
    let decls = names
        .iter()
        .map(|(n, _, _)| format!("{n} : REAL;"))
        .collect::<Vec<_>>()
        .join(" ");
    let body = names
        .iter()
        .map(|(n, expr, _)| {
            format!(
                "{n} := {};",
                expr.replace("(1", "(one * 1").replace("(2", "(one * 2")
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    let st = program_text(
        tmp.path(),
        &format!(
            "PROGRAM main\nVAR one : REAL := 1.0; {decls} L_SIN : LREAL; END_VAR\n\
             {body}\nL_SIN := SIN(REAL_TO_LREAL(one));\nEND_PROGRAM\n"
        ),
        "prog.st",
    );
    let out = tmp.path().join("reals.wasm");
    iecf_build(&compiler, &st, &out, &[]);
    let (mut c, by_path) = loaded(&engine, &out, "A");
    call_ok(&mut c, "activate", json!({"slot": "A", "mode": "cold"}));
    call_ok(&mut c, "step", cycles(20));
    let aux = snap(&mut c).aux;

    let ulps = |a: f32, b: f32| {
        let [ia, ib] = [a, b].map(|v| {
            let i = i32::from_le_bytes(v.to_le_bytes()) as i64;
            if i >= 0 {
                i
            } else {
                -0x8000_0000 - i
            }
        });
        (ia - ib).abs()
    };

    for (name, _, want) in names {
        let got = f32_at(&aux, sym(&by_path, &format!("{P}{name}")));
        assert!(
            ulps(got, want as f32) <= 1,
            "{name}: {got:?} vs {:?}",
            want as f32
        );
    }
    for name in ["R_SQRT", "R_LOG", "R_EXPT"] {
        // exact, or correctly rounded
        let want = names.iter().find(|(n, _, _)| *n == name).unwrap().2;
        let got = f32_at(&aux, sym(&by_path, &format!("{P}{name}")));
        assert_eq!(got, want as f32, "{name}: {got:?}");
    }
    let l_sin = f64_at(&aux, sym(&by_path, &format!("{P}L_SIN")));
    let sin1 = 1.0f64.sin();
    let ulp = f64::from_bits(sin1.to_bits() + 1) - sin1;
    assert!((l_sin - sin1).abs() <= ulp);
    call_ok(&mut c, "stop", Value::Null);
}

/// The glue's table is the types' leaves, shared by the variables of a
/// type, an array one element's (iecf_glue.c): two instances of a block,
/// an array of structures, each value where its symbol says. Its copy
/// plan holds 256 runs: 300 times are 300 conversions, the rest copied a
/// value at a time - each still right every scan. A write from outside
/// lands in the element and the instance it names.
#[test]
fn test_shared_leaves_and_a_long_plan_reach_every_value() {
    let Some(compiler) = iecf() else { return };
    let engine = start_engine();
    let tmp = tempfile::tempdir().unwrap();
    let st = program_text(
        tmp.path(),
        "
TYPE Pt : STRUCT x : DINT; t : TIME; y : INT; END_STRUCT; END_TYPE
FUNCTION_BLOCK Cnt
  VAR_INPUT inc : DINT; END_VAR
  VAR_OUTPUT total : DINT; END_VAR
  total := total + inc;
END_FUNCTION_BLOCK
PROGRAM main
  VAR n : DINT; k : INT; a : Cnt; b : Cnt; pts : ARRAY[1..4] OF Pt; ts : ARRAY[1..300] OF TIME;
      w : DINT; END_VAR
  n := n + 1;
  a(inc := 1); b(inc := 2);
  FOR k := 1 TO 4 DO pts[k].x := n * k; pts[k].t := T#1ms * k; pts[k].y := INT#7 * k; END_FOR;
  FOR k := 1 TO 300 DO ts[k] := T#1ms * k + T#1s * n; END_FOR;
END_PROGRAM
",
        "prog.st",
    );
    let out = tmp.path().join("shared.wasm");
    iecf_build(&compiler, &st, &out, &[]);
    let (mut c, by_path) = loaded(&engine, &out, "A");
    call_ok(&mut c, "activate", json!({"slot": "A", "mode": "cold"}));
    call_ok(&mut c, "step", cycles(40));
    let aux = snap(&mut c).aux;
    let s_ = |p: &str| sym(&by_path, &format!("{P}{p}"));
    let dint = |aux: &[u8], path: &str| i32_at(aux, s_(path)) as i64;

    let n = dint(&aux, "N");
    assert!(n > 0);
    assert!(dint(&aux, "A.TOTAL") == n && dint(&aux, "B.TOTAL") == 2 * n);
    for k in 1..=4i64 {
        assert_eq!(dint(&aux, &format!("PTS[{k}].X")), n * k);
        assert_eq!(ns(&aux, s_(&format!("PTS[{k}].T"))), k * 1_000_000);
        assert_eq!(i16_at(&aux, s_(&format!("PTS[{k}].Y"))) as i64, 7 * k);
    }
    let ks = [1i64, 150, 256, 257, 300];
    assert_eq!(
        ks.map(|k| ns(&aux, s_(&format!("TS[{k}]")))),
        ks.map(|k| k * 1_000_000 + n * 1_000_000_000)
    );
    // Written from outside: the element's and the instance's own field.
    for (path, value) in [("PTS[3].X", -12345i32), ("B.TOTAL", 100000)] {
        let r = write_at(&mut c, s_(path), &value.to_le_bytes(), "aux");
        assert!(ok(&r), "{r}");
        assert_eq!(i32_at(&snap(&mut c).aux, s_(path)), value);
    }
    call_ok(&mut c, "step", cycles(10));
    let aux = snap(&mut c).aux;
    let n2 = dint(&aux, "N");
    assert_eq!(dint(&aux, "PTS[3].X"), n2 * 3); // the program sets it again each scan
    assert!(dint(&aux, "B.TOTAL") >= 100000); // b's own, which it adds 2 to a scan
    assert_eq!(dint(&aux, "A.TOTAL"), n2); // a's untouched
}
