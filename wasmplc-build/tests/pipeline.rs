//! test_pipeline.py, ported: both `wasmplc-build` paths, verified against a
//! real scan engine - the offsets/symbols each path computes are checked
//! by actually reading them back out of the live shared-memory mirror, not
//! just asserted internally consistent.
//!
//! Each test that runs a program starts a scan engine of its own
//! (`--dt-us 1000`, the Python `scan_engine` fixture's), once per compiler
//! it builds with. The engine not built is a failure that says how, never
//! a skip.

#[path = "support/scan_run.rs"]
mod scan_run;
mod support;

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use scan_run::{read_shm_consistent, write_entry, Client, ScanEngine};
use serde_json::{json, Value};
use support::{
    for_each_compiler, installed_compiler, run_build, said, schedule, section_json, toolchain_dir,
    Compiler,
};
use wasmplc_modkit::wasm_cc::ZIG_VERSION;

// ---- the harness: what the Python file's helpers were ----

/// A scan engine of the test's own (conftest's `scan_engine` fixture).
fn scan_engine() -> ScanEngine {
    ScanEngine::builder().start()
}

fn examples() -> PathBuf {
    toolchain_dir().join("examples")
}

fn temporary_dir() -> tempfile::TempDir {
    tempfile::tempdir().expect("a temporary folder")
}

/// One compiler, or why not (the `iecf_bin` / `matiec_paths` fixtures of
/// the tests that are about one compiler and say so in their names).
fn only(name: &'static str) -> Option<Compiler> {
    match installed_compiler(name) {
        Ok(compiler) => Some(compiler),
        Err(why) => {
            eprintln!("skipped: {why}");
            None
        }
    }
}

/// An example built with `compiler`, `extra` given as `--<flag> <value>`
/// (the Python's `_build_st`, which ran with check=True).
fn build_st(source: &str, out: &Path, compiler: &Compiler, extra: &[(&str, &Path)]) {
    let mut args: Vec<String> = vec![
        "st".into(),
        examples().join(source).display().to_string(),
        "-o".into(),
        out.display().to_string(),
    ];
    args.extend(compiler.flags.iter().cloned());
    for (flag, value) in extra {
        args.push(format!("--{flag}"));
        args.push(value.display().to_string());
    }
    let output = run_build(args, &compiler.environment);
    assert!(output.status.success(), "{}", said(&output));
    assert!(out.exists());
}

/// `build_st` with the name and version every test gives.
fn build_example(source: &str, out: &Path, compiler: &Compiler, name: &str, version: &str) {
    let mut args: Vec<String> = vec![
        "st".into(),
        examples().join(source).display().to_string(),
        "-o".into(),
        out.display().to_string(),
    ];
    args.extend(compiler.flags.iter().cloned());
    args.extend([
        "--name".into(),
        name.into(),
        "--version".into(),
        version.into(),
    ]);
    let output = run_build(args, &compiler.environment);
    assert!(output.status.success(), "{}", said(&output));
    assert!(out.exists());
}

/// A source text built with `compiler` (the Python's `_build_text`): its
/// output, whatever it ended with.
fn build_text(
    source: &Path,
    out: &Path,
    compiler: &Compiler,
    extra: &[&str],
) -> std::process::Output {
    let mut args: Vec<String> = vec![
        "st".into(),
        source.display().to_string(),
        "-o".into(),
        out.display().to_string(),
    ];
    args.extend(compiler.flags.iter().cloned());
    args.extend(extra.iter().map(|s| s.to_string()));
    run_build(args, &compiler.environment)
}

/// `spec` mode's demo mixer, built to `out`.
fn build_spec_mixer(out: &Path) {
    let output = run_build(
        [
            "spec".to_string(),
            examples()
                .join("demo_mixer.vars.json")
                .display()
                .to_string(),
            examples().join("demo_mixer_logic.c").display().to_string(),
            "-o".into(),
            out.display().to_string(),
        ],
        &[],
    );
    assert!(output.status.success(), "{}", said(&output));
}

fn ok(answer: &Value) -> bool {
    answer["ok"] == json!(true)
}

fn load(c: &mut Client, slot: &str, path: &Path) -> Value {
    c.call(
        "load",
        json!({"slot": slot, "path": path.display().to_string()}),
    )
}

fn activate(c: &mut Client, slot: &str, mode: &str) -> Value {
    c.call("activate", json!({"slot": slot, "mode": mode}))
}

fn step(c: &mut Client, cycles: u64) -> Value {
    c.call("step", json!({"cycles": cycles}))
}

fn write(c: &mut Client, writes: Vec<Value>) -> Value {
    c.call("write", json!({"writes": writes}))
}

fn symbols(c: &mut Client, slot: &str) -> Vec<Value> {
    match c.call("symbols", json!({"slot": slot})).get("symbols") {
        Some(Value::Array(items)) => items.clone(),
        other => panic!("`symbols` gave no list: {other:?}"),
    }
}

/// The symbols of a slot by their path.
fn by_path(c: &mut Client, slot: &str) -> HashMap<String, Value> {
    symbols(c, slot)
        .into_iter()
        .map(|s| (s["path"].as_str().expect("a path").to_owned(), s))
        .collect()
}

/// The symbols of a slot by the last segment of their path.
fn by_last_name(c: &mut Client, slot: &str) -> HashMap<String, Value> {
    symbols(c, slot)
        .into_iter()
        .map(|s| {
            let path = s["path"].as_str().expect("a path");
            let name = path.rsplit('.').next().unwrap_or(path).to_owned();
            (name, s)
        })
        .collect()
}

/// The regions, read once, consistent.
struct Regions {
    pi: Vec<u8>,
    retain: Vec<u8>,
    aux: Vec<u8>,
}

fn regions(c: &mut Client) -> Regions {
    let status = c.call("status", Value::Null);
    let snapshot = read_shm_consistent(&status["shm"]);
    Regions {
        pi: snapshot.pi,
        retain: snapshot.retain,
        aux: snapshot.aux,
    }
}

fn offset(sym: &Value) -> usize {
    sym["offset"].as_u64().expect("an offset") as usize
}

fn bit(sym: &Value) -> Option<u8> {
    sym.get("bit").and_then(Value::as_u64).map(|b| b as u8)
}

fn has_bit(sym: &Value) -> bool {
    sym.get("bit").is_some()
}

fn flags(sym: &Value) -> Vec<&str> {
    sym["flags"]
        .as_array()
        .expect("flags")
        .iter()
        .map(|f| f.as_str().expect("a flag"))
        .collect()
}

/// Writes a BOOL symbol honoring its packed `bit` (wasmplc-1) if any -- a
/// whole-byte write to a packed BOOL would clobber its 7 siblings.
fn write_bool(c: &mut Client, sym: &Value, value: bool) -> Value {
    write(
        c,
        vec![write_entry(
            offset(sym) as u64,
            &[u8::from(value)],
            "pi",
            bit(sym),
        )],
    )
}

/// Reads a BOOL symbol from a raw region snapshot, packed or not.
fn read_bool(region: &[u8], sym: &Value) -> u8 {
    let byte = region[offset(sym)];
    match bit(sym) {
        Some(bit) => (byte >> bit) & 1,
        None => u8::from(byte != 0),
    }
}

fn bytes_at<const N: usize>(region: &[u8], at: usize) -> [u8; N] {
    region[at..at + N].try_into().expect("inside the region")
}

fn u8_at(region: &[u8], at: usize) -> u8 {
    region[at]
}

fn i16_at(region: &[u8], at: usize) -> i16 {
    i16::from_le_bytes(bytes_at(region, at))
}

fn i32_at(region: &[u8], at: usize) -> i32 {
    i32::from_le_bytes(bytes_at(region, at))
}

fn i64_at(region: &[u8], at: usize) -> i64 {
    i64::from_le_bytes(bytes_at(region, at))
}

fn f32_at(region: &[u8], at: usize) -> f32 {
    f32::from_le_bytes(bytes_at(region, at))
}

fn f64_at(region: &[u8], at: usize) -> f64 {
    f64::from_le_bytes(bytes_at(region, at))
}

/// A time out of a region - IEC's signed 64-bit nanoseconds
/// (wasmplc-core/spec/abi.md §6) - as (seconds, nanoseconds), floored as
/// Python's divmod.
fn timespec(region: &[u8], sym: &Value) -> (i64, i64) {
    assert_eq!(sym["size"], json!(8));
    divmod(i64_at(region, offset(sym)), 1_000_000_000)
}

fn divmod(value: i64, by: i64) -> (i64, i64) {
    (value.div_euclid(by), value.rem_euclid(by))
}

/// A STRING out of a region: its characters, then a zero byte, and zeros
/// to the end of its `size` bytes (wasmplc-core/spec/abi.md §6).
fn string(region: &[u8], sym: &Value) -> String {
    let at = offset(sym);
    let raw = &region[at..at + sym["size"].as_u64().expect("a size") as usize];
    let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
    let rest = raw.get(end + 1..).unwrap_or(&[]);
    assert!(
        rest.iter().all(|&b| b == 0),
        "nothing after the text but zeros"
    );
    // latin-1: each byte is the code point.
    raw[..end].iter().map(|&b| char::from(b)).collect()
}

/// Python's `math.ulp`.
fn ulp(x: f64) -> f64 {
    let x = x.abs();
    if x == f64::MAX {
        x - x.next_down()
    } else {
        x.next_up() - x
    }
}

// ---- the tests ----

#[test]
fn test_spec_mode_pipeline() {
    let tmp = temporary_dir();
    let out = tmp.path().join("demo_mixer.wasm");
    build_spec_mixer(&out);
    assert!(out.exists());

    let engine = scan_engine();
    let mut c = engine.client();
    let r = load(&mut c, "A", &out);
    assert!(ok(&r), "{r}");
    assert_eq!(r["identity"]["name"], json!("demo-mixer"));
    assert_eq!(r["pi_size"], json!(32));
    assert_eq!(r["retain_size"], json!(24));

    assert!(ok(&activate(&mut c, "A", "cold")));
    assert!(ok(&write(
        &mut c,
        vec![write_entry(0, b"\x01", "pi", None)]
    ))); // Main.di0
    let r = step(&mut c, 10);
    assert!(ok(&r), "{r}");

    // dout0 set by the seal-in, offset per gen_layout's layout
    assert_eq!(regions(&mut c).pi[2], 1);
}

#[test]
fn test_st_mode_pipeline() {
    for_each_compiler(&[], |compiler| {
        let tmp = temporary_dir();
        let out = tmp.path().join("demo_switch.wasm");
        build_example("demo_switch.st", &out, compiler, "demo-switch", "0.1.0");

        let engine = scan_engine();
        let mut c = engine.client();
        let r = load(&mut c, "A", &out);
        assert!(ok(&r), "{r}");
        assert_eq!(r["identity"]["name"], json!("demo-switch"));
        // What built it, for a person (wasmplc-core/spec/abi.md §4): the IEC
        // compiler and the C compiler by name and version, no path of the
        // machine that ran it.
        let toolchain = &r["identity"]["toolchain"];
        assert_eq!(toolchain["compiler"]["name"], json!(compiler.name));
        let version = toolchain["compiler"]["version"]
            .as_str()
            .expect("a version");
        assert!(!["", "unknown"].contains(&version), "{version}");
        assert_eq!(
            toolchain["cc"],
            json!({"name": "zig", "version": ZIG_VERSION})
        );
        assert!(toolchain.get("matiec").is_none());

        let symbols = symbols(&mut c, "A");
        assert_eq!(symbols.len(), 7); // 5 located (process image) + 2 VAR RETAIN
        let by_path: HashMap<_, _> = symbols
            .iter()
            .map(|s| (s["path"].as_str().unwrap().to_owned(), s.clone()))
            .collect();
        let di0 = &by_path["RES0.INSTANCE0.DI0"];
        let sp = &by_path["RES0.INSTANCE0.SP"];
        let dout0 = &by_path["RES0.INSTANCE0.DOUT0"];
        let pv = &by_path["RES0.INSTANCE0.PV"];
        assert_eq!(flags(di0), ["input"]);
        assert_eq!(flags(dout0), ["output"]);

        // demo_switch.st aliases by design since wasmplc-1: sp AT %IW0 shares
        // I bytes 0-1 with di0/di1's bits, pv AT %QW0 shares Q byte 0 with
        // dout0 -- 777 = 0x0309 keeps bit 0 (di0) set, so the seal-in holds
        // and pv's echoed bit 0 agrees with dout0's TRUE.
        assert!(bit(di0) == Some(0) && bit(dout0) == Some(0)); // packed BOOLs
        assert!(ok(&activate(&mut c, "A", "cold")));
        assert!(ok(&write_bool(&mut c, di0, true)));
        assert!(ok(&write(
            &mut c,
            vec![write_entry(
                offset(sp) as u64,
                &777u16.to_le_bytes(),
                "pi",
                None
            )]
        )));
        // demo_switch.st's TASK runs at T#10ms; scan engine here runs at 1ms
        // (--dt-us 1000) - the glue's elapsed-time accumulator (see
        // wasmplc-toolchain/wasmplc-build/README.md) only calls config_run__ once per real 10ms, so
        // 10 scans are needed to guarantee at least one tick.
        assert!(ok(&step(&mut c, 10)));

        let snap = regions(&mut c);
        assert_eq!(
            read_bool(&snap.pi, dout0),
            1,
            "real compiled IF di0 THEN dout0:=TRUE didn't run"
        );
        assert_eq!(
            i16_at(&snap.pi, offset(pv)),
            777,
            "real compiled 'pv := sp;' didn't run"
        );
    });
}

#[test]
fn test_retain_survives_online_swap() {
    // matiec's VAR RETAIN model (per-variable flags, reset every
    // MAIN_init__ call) doesn't map onto wasmplc-core/spec/abi.md §5
    // directly - matiec_retain bridges them. Regression test for that
    // bridge, not just the process-image path above.
    for_each_compiler(&[], |compiler| {
        let tmp = temporary_dir();
        let out = tmp.path().join("demo_switch.wasm");
        build_example("demo_switch.st", &out, compiler, "demo-switch", "0.2.0");

        let engine = scan_engine();
        let mut c = engine.client();
        assert!(ok(&load(&mut c, "A", &out)));
        assert!(ok(&load(&mut c, "B", &out))); // same program: a real online update

        let by_path = by_path(&mut c, "A");
        let scan_counter = &by_path["RES0.INSTANCE0.SCAN_COUNTER"];
        let di0 = &by_path["RES0.INSTANCE0.DI0"];
        let sp = &by_path["RES0.INSTANCE0.SP"];
        assert_eq!(flags(scan_counter), ["retain"]);

        let read_counter = |c: &mut Client| i32_at(&regions(c).retain, offset(scan_counter));

        // Same 10ms-task-vs-1ms-scan engine ratio as test_st_mode_pipeline
        // above: N real ticks needs 10*N scan engine cycles.
        assert!(ok(&activate(&mut c, "A", "cold")));
        assert!(ok(&write_bool(&mut c, di0, true)));
        assert!(ok(&write(
            &mut c,
            vec![write_entry(
                offset(sp) as u64,
                &100u16.to_le_bytes(),
                "pi",
                None
            )]
        )));
        assert!(ok(&step(&mut c, 200))); // -> 20 real ticks
        assert_eq!(read_counter(&mut c), 20);

        let r = activate(&mut c, "B", "online");
        assert!(ok(&r), "{r}");
        assert_eq!(
            read_counter(&mut c),
            20,
            "VAR RETAIN scan_counter did not survive the online swap"
        );

        assert!(ok(&step(&mut c, 50))); // -> 5 more real ticks
        assert_eq!(
            read_counter(&mut c),
            25,
            "retained counter should keep incrementing on the new instance"
        );
    });
}

#[test]
fn test_iecf_refuses_il_and_says_why() {
    // Ed.4 removed Instruction List; iecf reads none, and says so.
    let Some(iecf) = only("iecf") else { return };
    let tmp = temporary_dir();
    let r = run_build(
        [
            "st".to_string(),
            examples().join("demo_il.il").display().to_string(),
            "-o".into(),
            tmp.path().join("demo_il.wasm").display().to_string(),
            "--compiler".into(),
            "iecf".into(),
            "--iecf-bin".into(),
            iecf.flags[3].clone(),
        ],
        &[],
    );
    assert!(!r.status.success());
    let stderr = String::from_utf8_lossy(&r.stderr);
    assert!(
        stderr.contains("Instruction List") && stderr.contains("Ed.4"),
        "{stderr}"
    );
}

#[test]
fn test_matiec_builds_il() {
    // The glue operates on matiec's *output* C, not its input syntax -
    // should work identically for any of matiec's source languages. IL
    // (Instruction List) as the one concretely checked here.
    let Some(matiec) = only("matiec") else { return };
    let tmp = temporary_dir();
    let out = tmp.path().join("demo_il.wasm");
    build_example("demo_il.il", &out, &matiec, "demo-il", "0.1.0");

    let engine = scan_engine();
    let mut c = engine.client();
    let r = load(&mut c, "A", &out);
    assert!(ok(&r), "{r}");
    let by_path = by_path(&mut c, "A");
    let di0 = &by_path["RES0.INSTANCE0.DI0"];
    let dout0 = &by_path["RES0.INSTANCE0.DOUT0"];

    assert!(ok(&activate(&mut c, "A", "cold")));
    assert!(ok(&write_bool(&mut c, di0, true)));
    assert!(ok(&step(&mut c, 10))); // demo_il.il's TASK is also T#10ms, see above

    assert_eq!(
        read_bool(&regions(&mut c).pi, dout0),
        1,
        "real IL 'LD di0 / ST dout0' didn't run"
    );
}

#[test]
fn test_multitask_timing() {
    // matiec computes common_ticktime__ (the fastest TASK's period) and
    // expects config_run__(tick) to advance exactly once per that period -
    // NOT once per WasmPLC scan() call. Regression test for the glue's
    // elapsed-time accumulator (without it, a 50ms task alongside a 10ms
    // one would fire at whatever rate scan() happens to be called, not 5x
    // slower than the fast task).
    for_each_compiler(&[], |compiler| {
        let tmp = temporary_dir();
        let out = tmp.path().join("demo_multitask.wasm");
        build_example(
            "demo_multitask.st",
            &out,
            compiler,
            "demo-multitask",
            "0.1.0",
        );

        let engine = scan_engine();
        let mut c = engine.client();
        assert!(ok(&load(&mut c, "A", &out)));
        let by_path = by_path(&mut c, "A");
        let fast = &by_path["RES0.FAST_INST.COUNTER_FAST"];
        let slow = &by_path["RES0.SLOW_INST.COUNTER_SLOW"];

        assert!(ok(&activate(&mut c, "A", "cold")));
        // scan engine here runs at --dt-us 1000 (1ms); 100 scans = 100ms
        // simulated. fast task (10ms interval): ~10 fires. slow task (50ms
        // interval): ~2 fires. If the accumulator fix regressed and tick
        // advanced once per scan() instead, fast would read ~100 (10x too
        // many).
        for _ in 0..100 {
            assert!(ok(&step(&mut c, 1)));
        }

        let snap = regions(&mut c);
        let fast_count = i32_at(&snap.pi, offset(fast));
        let slow_count = i32_at(&snap.pi, offset(slow));
        assert!(
            (9..=11).contains(&fast_count),
            "fast task fired at the wrong rate: {fast_count}"
        );
        assert!(
            (1..=3).contains(&slow_count),
            "slow task fired at the wrong rate: {slow_count}"
        );
    });
}

#[test]
fn test_aux_region_fb_member_and_local_var() {
    // wasmplc-core/spec/abi.md §5a: a real TON timer's public interface
    // (IN/PT/Q/ET) and a plain PROGRAM-local variable, both exposed through
    // the aux region -- neither the process image nor the retain region
    // covers them. Also a regression test for the glue's __CURRENT_TIME
    // fix (it used to reset to one scan's dt_us every call instead of
    // accumulating, so ET could never advance past ~0).
    for_each_compiler(&[], |compiler| {
        let tmp = temporary_dir();
        let out = tmp.path().join("demo_fb_aux.wasm");
        build_example("demo_fb_aux.st", &out, compiler, "demo-fb-aux", "0.1.0");

        let engine = scan_engine();
        let mut c = engine.client();
        assert!(ok(&load(&mut c, "A", &out)));
        let by_path = by_path(&mut c, "A");

        let start_pb = &by_path["RES0.INSTANCE0.START_PB"];
        let fill_in = &by_path["RES0.INSTANCE0.FILL_TMR.IN"];
        let fill_q = &by_path["RES0.INSTANCE0.FILL_TMR.Q"];
        let fill_et = &by_path["RES0.INSTANCE0.FILL_TMR.ET"];
        let local_counter = &by_path["RES0.INSTANCE0.LOCAL_COUNTER"];
        assert_eq!(flags(fill_in), ["input", "aux"]);
        assert_eq!(flags(fill_q), ["output", "aux"]);
        assert_eq!(flags(local_counter), ["aux"]);
        // The compiler's own private TON bookkeeping must never be exposed.
        assert!(!by_path.contains_key("RES0.INSTANCE0.FILL_TMR.STATE"));
        assert!(!by_path.contains_key("RES0.INSTANCE0.FILL_TMR.PREV_IN"));

        assert!(ok(&activate(&mut c, "A", "cold")));
        assert!(ok(&write(
            &mut c,
            vec![write_entry(
                offset(start_pb) as u64,
                b"\x01",
                "pi",
                bit(start_pb)
            )]
        )));

        // 500 real 1ms scans = 500ms elapsed, well under PT=T#20s.
        assert!(ok(&step(&mut c, 500)));
        let aux = regions(&mut c).aux;
        assert_eq!(u8_at(&aux, offset(fill_in)), 1);
        // TIME: seconds + nanoseconds (wasmplc-core/spec/abi.md §6).
        let (sec, nsec) = timespec(&aux, fill_et);
        let et_500ms = sec * 1_000_000 + nsec.div_euclid(1000);
        assert!(
            (400_000..=500_000).contains(&et_500ms),
            "ET after 500ms real time: {et_500ms}us"
        );
        assert_eq!(u8_at(&aux, offset(fill_q)), 0); // PT not reached yet
                                                    // PROGRAM Main's body (including this assignment) only runs once per
                                                    // real TASK tick (T#10ms), not once per 1ms scan engine scan --
                                                    // 500ms / 10ms.
        let counter_500ms = i16_at(&aux, offset(local_counter));
        assert_eq!(
            counter_500ms, 50,
            "local_counter after 500ms / 10ms-task: {counter_500ms}"
        );

        // +20s more (past PT) -- Q fires, ET caps at PT exactly.
        for _ in 0..20 {
            assert!(ok(&step(&mut c, 1000)));
        }
        let aux = regions(&mut c).aux;
        assert_eq!(u8_at(&aux, offset(fill_q)), 1);
        let et_final = timespec(&aux, fill_et);
        assert_eq!(
            et_final,
            (20, 0),
            "ET should cap at PT (T#20s): {et_final:?}"
        );
    });
}

#[test]
fn test_a_variable_with_no_address_takes_a_write() {
    // wasmplc-core/spec/abi.md §5c: a plain PROGRAM-local REAL and a VAR
    // RETAIN are written from outside - the bytes through the module's
    // write box - and the NEXT SCAN acts on them. Writing the region alone
    // would not do: the scan's own backup would put the old value straight
    // back. Also the reason `write` takes bytes: 60 written to a REAL went
    // in as the integer 60 (florin, 2026-10-13), which the program read as
    // 8.4e-44.
    for_each_compiler(&[], |compiler| {
        let tmp = temporary_dir();
        let out = tmp.path().join("demo_setpoint.wasm");
        build_example("demo_setpoint.st", &out, compiler, "demo-setpoint", "0.1.0");

        let engine = scan_engine();
        let mut c = engine.client();
        assert!(ok(&load(&mut c, "A", &out)));
        let by_path = by_path(&mut c, "A");
        let setpoint = &by_path["RES0.INSTANCE0.SETPOINT"];
        let hot = &by_path["RES0.INSTANCE0.HOT"];
        let batches = &by_path["RES0.INSTANCE0.BATCHES"];
        let pt = &by_path["RES0.INSTANCE0.TMR.PT"];
        assert!(flags(setpoint) == ["aux"] && flags(batches).contains(&"retain"));

        assert!(ok(&activate(&mut c, "A", "cold")));

        assert!(ok(&step(&mut c, 20)));
        assert_eq!(f32_at(&regions(&mut c).aux, offset(setpoint)), 20.0);
        assert_eq!(regions(&mut c).aux[offset(hot)], 0);

        let r = write(
            &mut c,
            vec![
                write_entry(offset(setpoint) as u64, &60.0f32.to_le_bytes(), "aux", None),
                write_entry(offset(batches) as u64, &99i32.to_le_bytes(), "retain", None),
            ],
        );
        assert!(ok(&r), "{r}");
        // Seen at once - the region changed with the variable, before any scan.
        let snap = regions(&mut c);
        assert_eq!(f32_at(&snap.aux, offset(setpoint)), 60.0);
        assert_eq!(i32_at(&snap.retain, offset(batches)), 99);

        assert!(ok(&step(&mut c, 20)));
        let snap = regions(&mut c);
        assert_eq!(
            snap.aux[offset(hot)],
            1,
            "the program did not act on the written setpoint"
        );
        assert_eq!(f32_at(&snap.aux, offset(setpoint)), 60.0);
        assert_eq!(i32_at(&snap.retain, offset(batches)), 99);

        // Refused, and said why: a size that is not the variable's, an offset
        // that holds no variable, a bit on a variable with no address.
        let r = write(
            &mut c,
            vec![write_entry(offset(setpoint) as u64, &[0; 8], "aux", None)],
        );
        assert!(
            !ok(&r) && r["error"]["code"] == json!("INVALID_MODULE"),
            "{r}"
        );
        let r = write(
            &mut c,
            vec![write_entry(offset(setpoint) as u64 + 1, &[0], "aux", None)],
        );
        assert!(
            !ok(&r) && r["error"]["code"] == json!("INVALID_MODULE"),
            "{r}"
        );
        let r = write(
            &mut c,
            vec![write_entry(offset(hot) as u64, b"\x01", "aux", Some(0))],
        );
        assert!(!ok(&r), "{r}");
        // A function block's input takes a write too - the program then sets
        // it again on its next call, as it would on any PLC.
        let size = pt["size"].as_u64().unwrap() as usize;
        let r = write(
            &mut c,
            vec![write_entry(offset(pt) as u64, &vec![0; size], "aux", None)],
        );
        assert!(ok(&r), "{r}");
    });
}

#[test]
fn test_task_profiling() {
    // Real per-task timing (wasmplc-core/spec/abi.md §3,
    // wasmplc-runtime-linux/spec/scan-engine-protocol.md §2): the generated
    // task_run export + wasmplc.tasks metadata, exercised through the scan
    // engine's opt-in `profile` command -- not scan()/step, which this
    // regression test also checks are unaffected (the hot path must stay
    // untouched, see wasmplc-core/spec/abi.md §3).
    for_each_compiler(&[], |compiler| {
        let tmp = temporary_dir();
        let out = tmp.path().join("demo_multitask.wasm");
        build_example(
            "demo_multitask.st",
            &out,
            compiler,
            "demo-multitask",
            "0.1.0",
        );

        let engine = scan_engine();
        let mut c = engine.client();
        assert!(ok(&load(&mut c, "A", &out)));
        assert!(ok(&activate(&mut c, "A", "cold")));

        let st = c.call("status", Value::Null);
        assert_eq!(
            schedule(st["tasks"].as_array().expect("tasks")),
            vec![
                json!({"name": "FAST_TASK", "interval_us": 10000, "divisor": 1}),
                json!({"name": "SLOW_TASK", "interval_us": 50000, "divisor": 5}),
            ]
        );

        let r = c.call("profile", json!({"cycles": 100}));
        assert!(ok(&r), "{r}");
        let by_name: HashMap<&str, &Value> = r["tasks"]
            .as_array()
            .expect("tasks")
            .iter()
            .map(|t| (t["name"].as_str().unwrap(), t))
            .collect();
        assert_eq!(by_name["FAST_TASK"]["calls"], json!(100));
        assert_eq!(by_name["SLOW_TASK"]["calls"], json!(20));

        // scan()/step's own aggregate timing is untouched by any of the
        // above -- profile() never calls scan(), and vice versa
        // (wasmplc-core/spec/abi.md §3's whole point: task_run is purely
        // additive to the RUN hot path).
        assert!(ok(&step(&mut c, 10)));
        let st = c.call("status", Value::Null);
        assert_eq!(st["task"]["interval_us"], json!(1000));
    });
}

#[test]
fn test_io_map_module_loads_and_activates() {
    // wasmplc-toolchain/wasmplc-build/examples/demo_io.st + demo_io_map.json: the io_map.json
    // mechanism (ARCHITECTURE.md §7 - structured file -> spliced VAR_GLOBAL
    // -> wasmplc.io) end to end through a real compile and a real scan
    // engine `load`/`activate` -- the wasmplc.io section must not make an
    // otherwise-valid module unloadable, and a missing/inaccessible
    // physical device (no real PCF8574 or GPIO chip in the test sandbox)
    // must not fail activation at all: "a dead board is an input, not an
    // exception" (ARCHITECTURE.md §7), not a load/activate error.
    for_each_compiler(&[], |compiler| {
        let tmp = temporary_dir();
        let out = tmp.path().join("demo_io.wasm");
        let io_map = examples().join("demo_io_map.json");
        let name = PathBuf::from("demo-io");
        let version = PathBuf::from("0.1.0");
        build_st(
            "demo_io.st",
            &out,
            compiler,
            &[("name", &name), ("version", &version), ("io-map", &io_map)],
        );

        let engine = scan_engine();
        let mut c = engine.client();
        let r = load(&mut c, "A", &out);
        assert!(ok(&r), "{r}");

        let by_path = by_path(&mut c, "A");
        // Spliced globals live at CONFIGURATION scope, not inside the program
        // instance -- their paths are what the Workbench watches by.
        assert!(by_path.contains_key("PCF8574_20_PIN3"));
        assert!(by_path.contains_key("PCF8574_20_PIN4"));
        assert!(by_path.contains_key("GPIO0_5"));

        let r = activate(&mut c, "A", "cold");
        // must succeed even though /dev/i2c-1's pcf8574_20 isn't a real device
        assert!(ok(&r), "{r}");

        // The program must actually reach the channels through VAR_EXTERNAL:
        // write pin3's input location, run a task tick, expect pin4's output.
        let (pin3, pin4) = (&by_path["PCF8574_20_PIN3"], &by_path["PCF8574_20_PIN4"]);
        assert!(has_bit(pin3) && has_bit(pin4)); // io_map channels are packed BOOLs now
        assert!(ok(&write_bool(&mut c, pin3, true)));
        assert!(ok(&step(&mut c, 10))); // task is T#10ms, harness dt is 1ms
        assert_eq!(read_bool(&regions(&mut c).pi, pin4), 1);
        assert!(ok(&c.call("stop", Value::Null)));
    });
}

#[test]
fn test_matiec_io_map_address_collision_fails_with_clear_error() {
    // A program-text `AT %IX0.0` colliding with an io_map channel at the
    // same address must fail at build time with the address named - iec2c
    // itself exits 0 on the duplicate and the C stage then dies with
    // misleading errors (found via the Workbench's real-matiec Build:
    // 'POUS.h file not found'), so the build checks LOCATED_VARIABLES.h for
    // duplicates right after iec2c (matiec_symbols::check_unique_locations).
    // With iecf two variables at one address are one memory, as Ed.3 lets
    // them be (wasmplc-toolchain/wasmplc-build/IECF.md), and the build goes on.
    let Some(matiec) = only("matiec") else { return };
    let tmp = temporary_dir();
    let source = tmp.path().join("colliding.st");
    std::fs::write(
        &source,
        concat!(
            "PROGRAM Main\n",
            "VAR\n", // matiec rejects located + plain vars sharing one block
            "    start_button AT %IX0.0 : BOOL;\n",
            "END_VAR\n",
            "VAR\n",
            "    seen : BOOL;\n",
            "END_VAR\n",
            "seen := start_button;\n",
            "END_PROGRAM\n\n",
            "CONFIGURATION Config0\n",
            "    RESOURCE Res0 ON PLC\n",
            "        TASK task0(INTERVAL := T#10ms, PRIORITY := 0);\n",
            "        PROGRAM instance0 WITH task0 : Main;\n",
            "    END_RESOURCE\n",
            "END_CONFIGURATION\n",
        ),
    )
    .unwrap();
    let io_map = tmp.path().join("io_map.json");
    std::fs::write(
        &io_map,
        concat!(
            "{\"version\": 0,\n",
            " \"buses\": [{\"name\": \"gpio0\", \"kind\": \"gpio\", \"params\": {\"chip\": \"/dev/gpiochip0\"}}],\n",
            " \"io_modules\": [],\n",
            " \"channels\": [{\"owner\": \"gpio0\", \"channel\": \"0\", \"label\": \"gpio0_0\", \"direction\": \"input\", \"at\": \"%IX0.0\"}]}\n",
        ),
    )
    .unwrap();
    let io_map_text = io_map.display().to_string();
    let result = build_text(
        &source,
        &tmp.path().join("out.wasm"),
        &matiec,
        &["--io-map", &io_map_text],
    );
    assert!(!result.status.success());
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(stderr.contains("declared more than once"), "{stderr}");
    assert!(stderr.contains("%IX0.0"), "{stderr}");
    assert!(stderr.contains("VAR_EXTERNAL"), "{stderr}"); // the fix is named, not just the problem
}

#[test]
fn test_matiec_error_line_and_file_match_user_source() {
    // A syntax error on the user's line N, in a project whose I/O tags
    // force both splices, is reported by the build as `<user file>:N:` -
    // not the temp spliced copy, and not a shifted line number. Guards the
    // inline-splice fix (project_io) end-to-end through the real `st` entry
    // point.
    for_each_compiler(&[], |compiler| {
        let tmp = temporary_dir();
        let source = tmp.path().join("myprog.st");
        std::fs::write(
            &source,
            concat!(
                "PROGRAM Main\n",                                           // 1
                "VAR seen : BOOL; END_VAR\n",                               // 2
                "seen := START_BUTTON;\n", // 3  references a tag -> forces the splice
                "seen := AND TRUE;\n",     // 4  <- deliberate syntax error on user line 4
                "END_PROGRAM\n\n",         // 5, 6
                "CONFIGURATION Config0\n", // 7
                "    RESOURCE Res0 ON PLC\n", // 8
                "        TASK task0(INTERVAL := T#10ms, PRIORITY := 0);\n", // 9
                "        PROGRAM instance0 WITH task0 : Main;\n", // 10
                "    END_RESOURCE\n",      // 11
                "END_CONFIGURATION\n",     // 12
            ),
        )
        .unwrap();
        let io_map = tmp.path().join("io_map.json");
        std::fs::write(
            &io_map,
            concat!(
                "{\"version\": 0,\n",
                " \"buses\": [{\"name\": \"gpio0\", \"kind\": \"gpio\", \"params\": {\"chip\": \"/dev/gpiochip0\"}}],\n",
                " \"channels\": [{\"owner\": \"gpio0\", \"channel\": \"5\", \"direction\": \"input\",\n",
                "               \"at\": \"%IX0.5\", \"label\": \"START_BUTTON\"}]}\n",
            ),
        )
        .unwrap();
        let io_map_text = io_map.display().to_string();
        let result = build_text(
            &source,
            &tmp.path().join("out.wasm"),
            compiler,
            &["--io-map", &io_map_text],
        );
        assert!(!result.status.success());
        let out = said(&result);
        // The user's real file at the user's real line - not
        // `project_with_io.st` and not a line shifted by the spliced blocks.
        assert!(out.contains(&format!("{}:4:", source.display())), "{out}");
        assert!(!out.contains("project_with_io.st"), "{out}"); // temp name rewritten away
    });
}

#[test]
fn test_external_globals_round_trip() {
    // CONFIGURATION-level VAR_GLOBAL AT + PROGRAM VAR_EXTERNAL, end to end
    // through a real compiler, a real wasm compile, and a live scan engine.
    // Regression-pins the task_bridge fix (matiec_tasks'
    // find_config_header): task_bridge.c #includes POUS.c, whose
    // __INIT_EXTERNAL/__SET_EXTERNAL expansions call __GET_GLOBAL_x() --
    // without the configuration header's prototypes in that TU, those
    // implicitly declare as `int` and the wasm compile fails on the
    // pointer-return conversion. Value assertions, not just load success:
    // demo_external_globals' do0 := di0 OR local_toggle (toggle flips each
    // scan) makes do0 alternate while di0=0 -- proving __SET_EXTERNAL
    // writes land in the process image -- and pin at 1 once di0 is written
    // to 1 -- proving __GET_EXTERNAL reads come from it.
    for_each_compiler(&[], |compiler| {
        let tmp = temporary_dir();
        let out = tmp.path().join("demo_external_globals.wasm");
        build_example(
            "demo_external_globals.st",
            &out,
            compiler,
            "demo-globals",
            "0.1.0",
        );

        let engine = scan_engine();
        let mut c = engine.client();
        let r = load(&mut c, "A", &out);
        assert!(ok(&r), "{r}");
        let by_path = by_path(&mut c, "A");
        // Address-derived packed layout (wasmplc-1): I space is bytes 0-2
        // (g_di0 at %IX0.0 = byte 0 bit 0; g_ai0 at %IW1 = bytes 1-2), so the
        // Q space starts at byte 3 and g_do0 (%QX0.0) is byte 3 bit 0 -- NOT
        // declaration order anymore.
        let (g_di0, g_do0, g_ai0) = (&by_path["G_DI0"], &by_path["G_DO0"], &by_path["G_AI0"]);
        assert_eq!((&g_di0["offset"], &g_di0["bit"]), (&json!(0), &json!(0)));
        assert!((&g_ai0["offset"], &g_ai0["size"]) == (&json!(1), &json!(2)) && !has_bit(g_ai0));
        assert_eq!((&g_do0["offset"], &g_do0["bit"]), (&json!(3), &json!(0)));

        assert!(ok(&activate(&mut c, "A", "cold")));

        let do0 = |c: &mut Client| read_bool(&regions(c).pi, g_do0);

        // The fixture's TASK is T#10ms but this harness's scan engine steps
        // at 1ms, and the glue only advances the task tick once per full
        // common_ticktime -- so one program execution needs 10 stepped
        // cycles (same accounting demo_switch's own test does).
        let mut seq = Vec::new();
        for _ in 0..4 {
            assert!(ok(&step(&mut c, 10)));
            seq.push(do0(&mut c));
        }
        assert_eq!(
            seq,
            [0, 1, 0, 1],
            "do0 should alternate via local_toggle while di0=0, got {seq:?}"
        );

        assert!(ok(&write_bool(&mut c, g_di0, true)));
        let mut seq = Vec::new();
        for _ in 0..4 {
            assert!(ok(&step(&mut c, 10)));
            seq.push(do0(&mut c));
        }
        assert_eq!(
            seq,
            [1, 1, 1, 1],
            "do0 should pin at 1 once di0=1, got {seq:?}"
        );
        assert!(ok(&c.call("stop", Value::Null)));
    });
}

#[test]
fn test_math_functions_build_and_answer_right() {
    // Every math function matiec's standard library has used to fail at
    // LINK ("undefined symbol: iec_lib_sqrt" ...): the compiler leaves them
    // to the runtime, and a program module has no C library.
    // wasmplc-toolchain/modkit/libm/ (musl's) answers them now - checked here
    // against this platform's libm (as the Python checked against CPython's
    // math, which is the same libm), each within one unit in the last
    // place, on the real scan engine. Exact cases are exact: 2^10,
    // LOG(1000), 2.5 rounding.
    for_each_compiler(&[], |compiler| {
        let tmp = temporary_dir();
        let out = tmp.path().join("demo_math.wasm");
        build_example("demo_math.st", &out, compiler, "demo-math", "0.1.0");

        let engine = scan_engine();
        let mut c = engine.client();
        assert!(ok(&load(&mut c, "A", &out)));
        let by_name = by_last_name(&mut c, "A");
        assert!(ok(&activate(&mut c, "A", "cold")));
        assert!(ok(&step(&mut c, 20)));
        let aux = regions(&mut c).aux;

        let lreal = |name: &str| f64_at(&aux, offset(&by_name[name]));

        let expected = [
            ("R_SQRT", 2.0f64.sqrt()),
            ("R_SIN", 1.0f64.sin()),
            ("R_COS", 1.0f64.cos()),
            ("R_TAN", 1.0f64.tan()),
            ("R_ASIN", 0.5f64.asin()),
            ("R_ACOS", 0.5f64.acos()),
            ("R_ATAN", 1.0f64.atan()),
            ("R_EXP", 1.0f64.exp()),
            ("R_LN", 10.0f64.ln()),
        ];
        for (name, want) in expected {
            let got = lreal(name);
            assert!(
                (got - want).abs() <= ulp(want),
                "{name}: {got:?} vs {want:?}"
            );
        }
        assert_eq!(lreal("R_SQRT"), 2.0f64.sqrt()); // f64.sqrt is exact (IEEE)
        assert_eq!(lreal("R_LOG"), 3.0);
        assert_eq!(lreal("R_EXPT"), 1024.0);
        assert_eq!(lreal("R_STR"), 2.5);
        let r_real = f32_at(&aux, offset(&by_name["R_REAL"]));
        assert_eq!(r_real, 2.0f64.sqrt() as f32);
        // IEC rounds half to EVEN (matiec's __real_round, through fmod).
        assert_eq!(i16_at(&aux, offset(&by_name["I_HALF_EVEN"])), 2);
        assert_eq!(i16_at(&aux, offset(&by_name["I_HALF_UP"])), 4);
        assert!(ok(&c.call("stop", Value::Null)));
    });
}

#[test]
fn test_number_to_text_builds_and_reads_right() {
    // Every *_TO_STRING used to fail at LINK ("undefined symbol:
    // iec_lib_snprintf"). wasmplc-toolchain/modkit/printf/ (musl's vsnprintf)
    // formats them now - tests/printf.rs checks it against the C library
    // across ~99,000 cases; this runs the compiler's conversions on the
    // scan engine and checks the text, one BOOL per conversion.
    let departs = [(
        "matiec",
        "a bit string's text is hex ('16#ff'), a TOD's fraction microseconds",
    )];
    for_each_compiler(&departs, |compiler| {
        let tmp = temporary_dir();
        let out = tmp.path().join("demo_to_string.wasm");
        build_example(
            "demo_to_string.st",
            &out,
            compiler,
            "demo-to-string",
            "0.1.0",
        );

        let engine = scan_engine();
        let mut c = engine.client();
        assert!(ok(&load(&mut c, "A", &out)));
        let by_name = by_last_name(&mut c, "A");
        assert!(ok(&activate(&mut c, "A", "cold")));
        assert!(ok(&step(&mut c, 20)));
        let aux = regions(&mut c).aux;

        let mut checks: Vec<&String> = by_name.keys().filter(|n| n.starts_with("OK_")).collect();
        checks.sort();
        assert_eq!(checks.len(), 13);
        let wrong: Vec<&&String> = checks
            .iter()
            .filter(|n| u8_at(&aux, offset(&by_name[n.as_str()])) != 1)
            .collect();
        assert!(
            wrong.is_empty(),
            "these conversions read differently: {wrong:?}"
        );
        // REAL_TO_STRING's 7 digits (matiec_overrides.h): '0.1', not
        // matiec's '0.1000000015'.
        assert_eq!(
            i16_at(&aux, offset(&by_name["REAL_TEXT_LEN"])),
            "0.1".len() as i16
        );
        assert!(ok(&c.call("stop", Value::Null)));
    });
}

#[test]
fn test_string_locals_build_and_run() {
    // A plain STRING local used to fail the whole build ("unknown IEC type
    // 'STRING'"), then built but was left out of the symbols. It is a
    // symbol now, laid out as wasmplc-core/spec/abi.md §6 has it, and RUNS:
    // CONCAT/LEN/=/< on it give the right answers, and the text itself
    // reads back from the aux region.
    for_each_compiler(&[], |compiler| {
        let tmp = temporary_dir();
        let out = tmp.path().join("demo_string.wasm");
        let result = build_text(&examples().join("demo_string.st"), &out, compiler, &[]);
        assert!(result.status.success(), "{}", said(&result));
        assert!(!String::from_utf8_lossy(&result.stderr).contains("not watchable"));

        let engine = scan_engine();
        let mut c = engine.client();
        assert!(ok(&load(&mut c, "A", &out)));
        let by_path = by_path(&mut c, "A");
        let message = &by_path["RES0.INSTANCE0.MESSAGE"];
        // A STRING with no length has the compiler's default (Ed.3 leaves it
        // to the implementer): its size, one more than it holds, says which.
        assert_eq!(
            (&message["type"], flags(message)),
            (&json!("STRING"), vec!["aux"])
        );
        assert!(message["size"].as_u64().unwrap() > ("hello world".len() + 1) as u64);
        let (msg_len, same) = (
            &by_path["RES0.INSTANCE0.MSG_LEN"],
            &by_path["RES0.INSTANCE0.SAME"],
        );
        let before = &by_path["RES0.INSTANCE0.BEFORE"];

        assert!(ok(&activate(&mut c, "A", "cold")));
        assert!(ok(&step(&mut c, 20)));
        let aux = regions(&mut c).aux;
        assert_eq!(string(&aux, message), "hello world");
        assert_eq!(string(&aux, &by_path["RES0.INSTANCE0.GREETING"]), "hello");
        assert_eq!(i16_at(&aux, offset(msg_len)), 11);
        assert_eq!(u8_at(&aux, offset(same)), 1);
        // Comparing strings links (the glue's memcmp) and orders them.
        assert_eq!(u8_at(&aux, offset(before)), 1);
        assert!(ok(&c.call("stop", Value::Null)));
    });
}

#[test]
fn test_time_types_build_run_and_retain() {
    // TIME/DATE/TOD/DT as seconds + nanoseconds, arithmetic on them
    // (`+ - /` failed to build: matiec writes `_____time_add`, which
    // nothing defined - matiec_overrides.h), and a RETAIN TIME, STRING and
    // DATE - refused or uncompilable before - carried across an online
    // change like any retained variable (wasmplc-core/spec/abi.md §5).
    for_each_compiler(&[], |compiler| {
        let tmp = temporary_dir();
        let out = tmp.path().join("demo_time_types.wasm");
        build_example(
            "demo_time_types.st",
            &out,
            compiler,
            "demo-time-types",
            "0.1.0",
        );

        let engine = scan_engine();
        let mut c = engine.client();
        assert!(ok(&load(&mut c, "A", &out)));
        assert!(ok(&load(&mut c, "B", &out)));
        let by = by_last_name(&mut c, "A");
        for (name, kind) in [
            ("ELAPSED", "TIME"),
            ("SHIFT_START", "TOD"),
            ("STAMP", "DT"),
            ("TODAY", "DATE"),
        ] {
            assert_eq!(
                (&by[name]["type"], &by[name]["size"]),
                (&json!(kind), &json!(8)),
                "{name}"
            );
        }
        for name in ["HOLD", "NOTE", "SINCE", "TICKS"] {
            assert_eq!(flags(&by[name]), ["retain"], "{name}");
        }

        assert!(ok(&activate(&mut c, "A", "cold")));
        // A few task ticks (T#10ms over the harness's 1 ms scans); the
        // program counts them, and every expectation follows from that count.
        assert!(ok(&step(&mut c, 30)));
        let s = regions(&mut c);
        let (aux, retain) = (&s.aux, &s.retain);
        let ticks = i64::from(i32_at(retain, offset(&by["TICKS"])));
        assert!(ticks >= 2);
        let elapsed_ns = 1_500_000_000 + ticks * 10_000_000; // T#1500ms + n x T#10ms
        assert_eq!(
            timespec(aux, &by["ELAPSED"]),
            divmod(elapsed_ns, 1_000_000_000)
        );
        assert_eq!(
            timespec(aux, &by["HALF"]),
            divmod(elapsed_ns.div_euclid(2), 1_000_000_000)
        );
        assert_eq!(
            timespec(aux, &by["GAP"]),
            divmod(elapsed_ns - 500_000_000, 1_000_000_000)
        );
        assert_eq!(
            timespec(aux, &by["SHIFT_START"]),
            (14 * 3600 + 30 * 60 + 15 + ticks, 250_000_000)
        );
        assert_eq!(
            timespec(aux, &by["STAMP"]),
            (20730 * 86400 + 52215 + ticks, 0)
        ); // from 14:30:15
        assert_eq!(timespec(aux, &by["TODAY"]), (20730 * 86400, 0)); // 2026-10-04
        assert_eq!(timespec(retain, &by["HOLD"]), (5, 0));
        assert_eq!(string(retain, &by["NOTE"]), "kept");
        assert_eq!(timespec(retain, &by["SINCE"]), (10957 * 86400, 0)); // 2000-01-01

        let r = activate(&mut c, "B", "online");
        assert!(ok(&r), "{r}");
        let carried = r["retain"]["carried"].as_array().expect("carried");
        for name in ["HOLD", "NOTE", "SINCE", "TICKS"] {
            assert!(
                carried.contains(&json!(format!("RES0.INSTANCE0.{name}"))),
                "{r}"
            );
        }
        assert!(ok(&step(&mut c, 10)));
        let retain = regions(&mut c).retain;
        assert_eq!(i64::from(i32_at(&retain, offset(&by["TICKS"]))), ticks + 1);
        assert_eq!(string(&retain, &by["NOTE"]), "kept");
        assert_eq!(timespec(&retain, &by["HOLD"]), (5, 0));
        assert!(ok(&c.call("stop", Value::Null)));
    });
}

fn build_globals_example(out: &Path, compiler: &Compiler) {
    let name = PathBuf::from("demo-globals-file");
    let version = PathBuf::from("0.1.0");
    let globals = examples().join("demo_globals.gvl");
    build_st(
        "demo_globals.st",
        out,
        compiler,
        &[
            ("name", &name),
            ("version", &version),
            ("globals", &globals),
        ],
    );
}

#[test]
fn test_globals_file_round_trip() {
    // globals.gvl end to end (spec/io-tags.md §7): plain globals used by
    // name from a PROGRAM and a FUNCTION_BLOCK with no VAR_EXTERNAL of
    // their own, through a real compiler, a real wasm compile and a live
    // scan engine. A plain global is watchable (the aux region), and a
    // RETAIN global lives in the retain region and is carried across an
    // online change like a program's own.
    for_each_compiler(&[], |compiler| {
        let tmp = temporary_dir();
        let out = tmp.path().join("demo_globals.wasm");
        build_globals_example(&out, compiler);

        let engine = scan_engine();
        let mut c = engine.client();
        assert!(ok(&load(&mut c, "A", &out)));
        assert!(ok(&load(&mut c, "B", &out)));
        let by_path = by_path(&mut c, "A");
        let counter = &by_path["COUNTER"];
        let (speed, total) = (&by_path["SPEED"], &by_path["TOTAL"]);
        assert!(flags(counter) == ["aux"] && flags(speed) == ["aux"]);
        assert_eq!(flags(total), ["retain"]);

        assert!(ok(&activate(&mut c, "A", "cold")));
        // 10 task ticks (T#10ms over the harness's 1ms scans).
        assert!(ok(&step(&mut c, 100)));
        let s = regions(&mut c);
        assert_eq!(f32_at(&s.aux, offset(speed)), 1.5);
        assert_eq!(i16_at(&s.aux, offset(counter)), 30);
        assert_eq!(i32_at(&s.retain, offset(total)), 10);

        let r = activate(&mut c, "B", "online");
        assert!(ok(&r), "{r}");
        assert!(
            r["retain"]["carried"]
                .as_array()
                .expect("carried")
                .contains(&json!("TOTAL")),
            "{r}"
        );
        assert!(ok(&step(&mut c, 50)));
        assert_eq!(i32_at(&regions(&mut c).retain, offset(total)), 15);
        assert!(ok(&c.call("stop", Value::Null)));
    });
}

#[test]
fn test_a_global_constant_is_watched_with_its_value() {
    // Every variable a program can read is a symbol (wasmplc-core/spec/abi.md
    // §4) - a VAR_GLOBAL CONSTANT too, which reads its value.
    for_each_compiler(&[], |compiler| {
        let tmp = temporary_dir();
        let out = tmp.path().join("demo_globals.wasm");
        build_globals_example(&out, compiler);
        let engine = scan_engine();
        let mut c = engine.client();
        assert!(ok(&load(&mut c, "A", &out)));
        let increment = by_path(&mut c, "A")["INCREMENT"].clone();
        assert!(ok(&activate(&mut c, "A", "cold")));
        assert!(ok(&step(&mut c, 10)));
        assert_eq!(i16_at(&regions(&mut c).aux, offset(&increment)), 3);
        assert!(ok(&c.call("stop", Value::Null)));
    });
}

#[test]
fn test_globals_file_error_names_its_own_line() {
    // A type the compiler refuses in globals.gvl is reported on
    // globals.gvl's own line - not on the line of the generated source it
    // was spliced into - and a mistake in the program after it keeps its
    // own line.
    for_each_compiler(&[], |compiler| {
        let tmp = temporary_dir();
        let gvl = tmp.path().join("globals.gvl");
        std::fs::write(
            &gvl,
            "VAR_GLOBAL\n    a : INT;\n    b : NO_SUCH_TYPE;\nEND_VAR\n",
        )
        .unwrap();
        let src = tmp.path().join("project.st");
        std::fs::write(
            &src,
            concat!(
                "PROGRAM main\n",
                "  a := a + 1;\n",
                "END_PROGRAM\n",
                "CONFIGURATION Config0\n",
                "    RESOURCE Res0 ON PLC\n",
                "        TASK t(INTERVAL := T#10ms, PRIORITY := 0);\n",
                "        PROGRAM p0 WITH t : main;\n",
                "    END_RESOURCE\n",
                "END_CONFIGURATION\n",
            ),
        )
        .unwrap();
        let gvl_text = gvl.display().to_string();
        let result = build_text(
            &src,
            &tmp.path().join("x.wasm"),
            compiler,
            &["--globals", &gvl_text],
        );
        assert!(!result.status.success());
        let out = said(&result);
        assert!(out.contains(&format!("{}:3", gvl.display())), "{out}");
        assert!(!out.contains("project_gen.st"), "{out}");
    });
}

const GPIO_WORDVIEW_ST: &str = "\
PROGRAM Main
VAR_EXTERNAL
    gpio0_5 : BOOL;
    gpio0_17 : BOOL;
END_VAR
VAR
    in_word AT %IW0 : WORD;   (* word view over the gpio input byte *)
END_VAR
gpio0_17 := gpio0_5;
END_PROGRAM

CONFIGURATION Config0
    RESOURCE Res0 ON PLC
        TASK task0(INTERVAL := T#10ms, PRIORITY := 0);
        PROGRAM instance0 WITH task0 : Main;
    END_RESOURCE
END_CONFIGURATION
";

const GPIO_WORDVIEW_MAP: &str = r#"{"version": 0,
 "buses": [{"name": "gpio0", "kind": "gpio", "params": {"chip": "/dev/gpiochip0"}}],
 "io_modules": [],
 "channels": [
   {"owner": "gpio0", "channel": "5", "label": "gpio0_5",  "direction": "input",  "at": "%IX0.5"},
   {"owner": "gpio0", "channel": "6", "label": "gpio0_6",  "direction": "input",  "at": "%IX0.6"},
   {"owner": "gpio0", "channel": "17", "label": "gpio0_17", "direction": "output", "at": "%QX2.1"}]}
"#;

#[test]
fn test_gpio_wordview_symbols_align() {
    // Regression: a PROGRAM-local located var (`in_word AT %IW0`) mixed
    // with CONFIGURATION-global io_map channels. matiec orders these two
    // scopes differently in LOCATED_VARIABLES.h vs VARIABLES.csv, so the
    // old positional symbol join scrambled every symbol (gpio0_5 came out
    // typed WORD, its value unreadable). extract_symbols now pairs by the
    // mangled address name from the generated __INIT_*LOCATED code, so
    // every symbol is typed and located correctly - and the word view
    // aliases the same input byte the bit channels occupy (so its bit 5 IS
    // gpio line 5).
    //
    // Symbol alignment is the whole regression and is deterministic; the
    // runtime aliasing itself (bit write seen through the word view) is
    // covered hardware-independently by
    // test_packed_image_aliasing_round_trip, which uses no gpio driver -
    // here a real /dev/gpiochip0 in the sandbox would overwrite any written
    // input every scan.
    for_each_compiler(&[], |compiler| {
        let tmp = temporary_dir();
        let src = tmp.path().join("wv.st");
        std::fs::write(&src, GPIO_WORDVIEW_ST).unwrap();
        let map = tmp.path().join("wv_io.json");
        std::fs::write(&map, GPIO_WORDVIEW_MAP).unwrap();
        let out = tmp.path().join("wv.wasm");
        let map_text = map.display().to_string();
        let result = build_text(&src, &out, compiler, &["--io-map", &map_text]);
        assert!(result.status.success(), "{}", said(&result));

        let engine = scan_engine();
        let mut c = engine.client();
        assert!(ok(&load(&mut c, "A", &out)));
        let by_path = by_path(&mut c, "A");
        let g5 = &by_path["GPIO0_5"];
        let g6 = &by_path["GPIO0_6"];
        let g17 = &by_path["GPIO0_17"];
        let inw = &by_path["RES0.INSTANCE0.IN_WORD"];
        // Each symbol correctly typed and physically located - the exact
        // thing the scrambled positional join got wrong.
        assert!(g5["type"] == json!("BOOL") && (offset(g5), bit(g5)) == (0, Some(5))); // line 5  -> %IX0.5
        assert!(g6["type"] == json!("BOOL") && (offset(g6), bit(g6)) == (0, Some(6))); // line 6  -> %IX0.6
        assert!(g17["type"] == json!("BOOL") && bit(g17) == Some(1)); // line 17 -> %QX2.1
        assert!(inw["type"] == json!("WORD") && offset(inw) == 0 && !has_bit(inw));
        // The word view overlaps the input byte the bit channels live in.
        assert!(offset(inw) == offset(g5) && offset(g5) == offset(g6) && offset(g6) == 0);
    });
}

const ALIASING_ST: &str = "\
PROGRAM main
VAR
    flag AT %IX0.3 : BOOL;    (* bit view of I byte 0 *)
    inb  AT %IB0  : BYTE;     (* byte view of the SAME I byte *)
    mirror_b AT %QB0 : BYTE;
    seen AT %QX1.5 : BOOL;
END_VAR
mirror_b := inb;
seen := flag;
END_PROGRAM

CONFIGURATION Config0
    RESOURCE Res0 ON PLC
        TASK task0(INTERVAL := T#10ms, PRIORITY := 0);
        PROGRAM instance0 WITH task0 : main;
    END_RESOURCE
END_CONFIGURATION
";

#[test]
fn test_packed_image_aliasing_round_trip() {
    // The heart of wasmplc-1 (wasmplc-core/spec/abi.md §2a): %IX0.3 and
    // %IB0 alias one packed byte, vendor-style. Through a real compiler +
    // a live scan engine: a byte write is observed through the bit view, a
    // bit write through the byte view, and the module's own pi_size equals
    // the packed layout's (pi_layout.h and wasmplc.symbols come from one
    // pass).
    for_each_compiler(&[], |compiler| {
        let tmp = temporary_dir();
        let src = tmp.path().join("aliasing.st");
        std::fs::write(&src, ALIASING_ST).unwrap();
        let out = tmp.path().join("aliasing.wasm");
        let result = build_text(&src, &out, compiler, &[]);
        assert!(result.status.success(), "{}", said(&result));

        let engine = scan_engine();
        let mut c = engine.client();
        let r = load(&mut c, "A", &out);
        assert!(ok(&r), "{r}");
        assert_eq!(r["identity"]["abi"], json!("wasmplc-2"));
        // I space: byte 0 (flag+inb alias it). Q space: bytes 1-2 (QB0 ->
        // byte 1, QX1.5 -> byte 2 bit 5). pi_size = 3 -- and the wasm
        // module's own exported pi_size must agree, or pi_layout.h and the
        // symbol table have diverged.
        assert_eq!(r["pi_size"], json!(3), "{r}");

        let by_path = by_path(&mut c, "A");
        let flag = &by_path["RES0.INSTANCE0.FLAG"];
        let inb = &by_path["RES0.INSTANCE0.INB"];
        let mirror_b = &by_path["RES0.INSTANCE0.MIRROR_B"];
        let seen = &by_path["RES0.INSTANCE0.SEEN"];
        assert_eq!((offset(flag), bit(flag)), (0, Some(3)));
        assert!((offset(inb), &inb["size"]) == (0, &json!(1)) && !has_bit(inb));
        assert_eq!((offset(mirror_b), &mirror_b["size"]), (1, &json!(1)));
        assert_eq!((offset(seen), bit(seen)), (2, Some(5)));

        assert!(ok(&activate(&mut c, "A", "cold")));
        // No M space here, so the whole image is I/O: the module's
        // pi_io_size (where M begins) is all 3 bytes - what a controller
        // refuses a write from the network into (spec/hmi.md §4b).
        assert_eq!(c.call("status", Value::Null)["shm"]["pi_io_size"], json!(3));

        // Byte write observed through the bit view: 0x08 sets exactly bit 3.
        assert!(ok(&write(
            &mut c,
            vec![write_entry(offset(inb) as u64, b"\x08", "pi", None)]
        )));
        assert!(ok(&step(&mut c, 10)));
        let pi = regions(&mut c).pi;
        assert_eq!(
            read_bool(&pi, seen),
            1,
            "program's `seen := flag` missed the byte-written bit 3"
        );
        assert_eq!(
            pi[offset(mirror_b)],
            0x08,
            "program's `mirror_b := inb` missed the byte"
        );

        // Bit write observed through the byte view: clearing flag's bit 3
        // empties the byte the program mirrors.
        assert!(ok(&write_bool(&mut c, flag, false)));
        assert!(ok(&step(&mut c, 10)));
        let pi = regions(&mut c).pi;
        assert_eq!(read_bool(&pi, seen), 0);
        assert_eq!(pi[offset(mirror_b)], 0x00);

        assert!(ok(&c.call("stop", Value::Null)));
    });
}

#[test]
fn test_task_profiling_unsupported_without_task_metadata() {
    // A module with no wasmplc.tasks/task_run (the spec-path toolchain
    // entry, which never generates them) degrades gracefully: no `tasks` in
    // status, NOT_SUPPORTED from `profile` -- never a crash or fabricated
    // numbers.
    let tmp = temporary_dir();
    let out = tmp.path().join("demo_mixer.wasm");
    build_spec_mixer(&out);

    let engine = scan_engine();
    let mut c = engine.client();
    assert!(ok(&load(&mut c, "A", &out)));
    assert!(ok(&activate(&mut c, "A", "cold")));

    assert!(c.call("status", Value::Null).get("tasks").is_none());

    let r = c.call("profile", json!({"cycles": 10}));
    assert!(!ok(&r));
    assert_eq!(r["error"]["code"], json!("NOT_SUPPORTED"));
}

#[test]
fn test_retain_migration_changed_layout() {
    // wasmplc-core/spec/abi.md §5 changed-layout retain migration. An
    // online change to a program whose VAR RETAIN layout differs must carry
    // matched variables by path+type, cold-default newly added ones (NOT
    // zero, NOT bytes from a dropped variable), drop removed ones, and
    // report each. v1's retain is {scan_counter:DINT, keep:INT:=7}; v2's is
    // {lead:INT:=99, scan_counter:DINT, added:INT:=42} -- scan_counter's
    // retain-region offset shifts (lead precedes it) and the total retain
    // size differs, so the old raw byte copy would be wrong (and its size
    // gate would have refused the swap outright).
    for_each_compiler(&[], |compiler| {
        let tmp = temporary_dir();
        let v1 = tmp.path().join("demo_retain_v1.wasm");
        let v2 = tmp.path().join("demo_retain_v2.wasm");
        build_example(
            "demo_retain_v1.st",
            &v1,
            compiler,
            "demo-retain-v1",
            "0.1.0",
        );
        build_example(
            "demo_retain_v2.st",
            &v2,
            compiler,
            "demo-retain-v2",
            "0.2.0",
        );

        let engine = scan_engine();
        let mut c = engine.client();
        assert!(ok(&load(&mut c, "A", &v1)));
        assert!(ok(&load(&mut c, "B", &v2)));

        let a = by_path(&mut c, "A");
        let b = by_path(&mut c, "B");
        let p = "RES0.INSTANCE0.";
        let (sc_a, sc_b) = (
            &a[&format!("{p}SCAN_COUNTER")],
            &b[&format!("{p}SCAN_COUNTER")],
        );
        let (lead_b, added_b) = (&b[&format!("{p}LEAD")], &b[&format!("{p}ADDED")]);
        // sanity: the offset really did move -> this is a genuine layout change
        assert_ne!(offset(sc_a), offset(sc_b));

        let read_i32 = |c: &mut Client, sym: &Value| i32_at(&regions(c).retain, offset(sym));
        let read_i16 = |c: &mut Client, sym: &Value| i16_at(&regions(c).retain, offset(sym));

        // run v1 for 20 real ticks (10ms task vs 1ms scan engine = 10 scans/tick)
        assert!(ok(&activate(&mut c, "A", "cold")));
        assert!(ok(&step(&mut c, 200)));
        assert_eq!(read_i32(&mut c, sc_a), 20);

        // online change to the differently-shaped v2
        let r = activate(&mut c, "B", "online");
        assert!(ok(&r), "{r}");
        let rep = &r["retain"];
        assert!(rep.is_object() && rep["migrated"] == json!(true), "{r}");
        assert!(
            rep["carried"]
                .as_array()
                .unwrap()
                .contains(&json!(format!("{p}SCAN_COUNTER"))),
            "{rep}"
        );
        let added: BTreeSet<&str> = rep["added"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        let lead_path = format!("{p}LEAD");
        let added_path = format!("{p}ADDED");
        assert_eq!(
            added,
            BTreeSet::from([lead_path.as_str(), added_path.as_str()]),
            "{rep}"
        );
        assert_eq!(rep["dropped"], json!([format!("{p}KEEP")]), "{rep}");

        // carried by path+type despite the offset shift
        assert_eq!(
            read_i32(&mut c, sc_b),
            20,
            "scan_counter not carried across the changed layout"
        );
        // added vars get their IEC cold default -- not zero, not the dropped var's bytes
        assert_eq!(
            read_i16(&mut c, lead_b),
            99,
            "added retain var `lead` should be its cold default 99"
        );
        assert_eq!(
            read_i16(&mut c, added_b),
            42,
            "added retain var `added` should be its cold default 42"
        );

        // and the carried counter keeps incrementing on the new instance
        assert!(ok(&step(&mut c, 50)));
        assert_eq!(read_i32(&mut c, sc_b), 25);
    });
}

#[test]
fn test_sfc_language_pipeline() {
    // The graphical-language build payload, end to end: demo_sfc.st's POU
    // is byte-for-byte what the Workbench SFC generator emits for its demo
    // chart (the "demo chart parity" test in workbench sfc-generate.test.ts
    // guards the match) plus the CONFIGURATION the server generates from
    // wasmplc.json. The step and action semantics are Ed.3 6.7's: a step's
    // actions run from the scan it is entered, and an action runs a final
    // time after its Q falls - so its P action counts twice an entry
    // (spec/graphical-languages.md §2).
    let departs = [(
        "matiec",
        "the transitions are tested before the actions, and an action has no final scan",
    )];
    for_each_compiler(&departs, |compiler| {
        let tmp = temporary_dir();
        let out = tmp.path().join("demo_sfc.wasm");
        build_example("demo_sfc.st", &out, compiler, "demo-sfc", "0.1.0");

        let engine = scan_engine();
        let mut c = engine.client();
        let r = load(&mut c, "A", &out);
        assert!(ok(&r), "{r}");
        let by_path = by_path(&mut c, "A");
        let start = &by_path["RES0.INSTANCE0.START"];
        let running = &by_path["RES0.INSTANCE0.RUNNING"];
        let entries = &by_path["RES0.INSTANCE0.ENTRIES"];

        // SFC runtime states ride the aux region (matiec_aux's
        // sfc_state_fields): step activity as `<step>.X`, action activity as
        // `<action>.Q` - the SFC editor's live highlighting watches exactly
        // these. Legal IEC syntax, matiec's own CSV paths. Transition debug
        // flags stay unexposed.
        let idle_x = &by_path["RES0.INSTANCE0.IDLE.X"];
        let active_x = &by_path["RES0.INSTANCE0.ACTIVE.X"];
        let activemode_q = &by_path["RES0.INSTANCE0.ACTIVEMODE.Q"];
        assert!(flags(idle_x) == ["sfc-step", "aux"] && idle_x["type"] == json!("BOOL"));
        assert_eq!(flags(activemode_q), ["sfc-action", "aux"]);
        assert!(!by_path.contains_key("RES0.INSTANCE0.IDLE->ACTIVE"));

        let read_state = |c: &mut Client| {
            let snap = regions(c);
            (
                read_bool(&snap.pi, running),
                i16_at(&snap.pi, offset(entries)),
            )
        };
        let read_sfc_states = |c: &mut Client| {
            let aux = regions(c).aux;
            (
                u8_at(&aux, offset(idle_x)),
                u8_at(&aux, offset(active_x)),
                u8_at(&aux, offset(activemode_q)),
            )
        };

        // T#10ms task on a 1ms scan engine: 30 cycles = 3 task ticks, enough
        // to settle transition + action for each phase below.
        assert!(ok(&activate(&mut c, "A", "cold")));
        assert!(ok(&step(&mut c, 30)));
        assert_eq!(
            read_state(&mut c),
            (0, 0),
            "initial step Idle should hold running=FALSE"
        );
        assert_eq!(
            read_sfc_states(&mut c),
            (1, 0, 0),
            "aux: Idle.X set, Active.X clear at rest"
        );

        // start -> Idle-to-Active transition: N action drives running TRUE,
        // and the P (pulse) action counts the ACTIVATION, not every scan -
        // twice: its pulse, and its final scan.
        assert!(ok(&write_bool(&mut c, start, true)));
        assert!(ok(&step(&mut c, 30)));
        assert_eq!(
            read_state(&mut c),
            (1, 2),
            "Active step: running=TRUE, one pulse and its final scan"
        );
        assert_eq!(
            read_sfc_states(&mut c),
            (0, 1, 1),
            "aux: Active.X + ActiveMode.Q set while in Active"
        );

        // NOT start -> back to Idle: N action of Idle rewrites running FALSE.
        assert!(ok(&write_bool(&mut c, start, false)));
        assert!(ok(&step(&mut c, 30)));
        assert_eq!(
            read_state(&mut c),
            (0, 2),
            "back in Idle: running=FALSE, pulse count kept"
        );
        assert_eq!(
            read_sfc_states(&mut c),
            (1, 0, 0),
            "aux: back to Idle.X, action state cleared"
        );

        // A second activation pulses once more.
        assert!(ok(&write_bool(&mut c, start, true)));
        assert!(ok(&step(&mut c, 30)));
        assert_eq!(
            read_state(&mut c),
            (1, 4),
            "second activation: one more pulse"
        );
    });
}

#[test]
fn test_sfc_manual_mode() {
    // spec/debugging.md §2: HOLD freezes the chart - no transition is
    // cleared - and a step moved by hand is a step entered: its time starts
    // and its P action runs, twice (Ed.3 6.7.4: the pulse, and the final
    // scan an action has after its Q falls).
    let departs = [(
        "matiec",
        "a step moved by hand runs no edge action, and an action has no final scan",
    )];
    for_each_compiler(&departs, |compiler| {
        let tmp = temporary_dir();
        let out = tmp.path().join("demo_sfc.wasm");
        build_example("demo_sfc.st", &out, compiler, "demo-sfc", "0.1.0");
        let engine = scan_engine();
        let mut c = engine.client();
        assert!(ok(&load(&mut c, "A", &out)));
        let symbols = symbols(&mut c, "A");
        let by_path: HashMap<String, Value> = symbols
            .iter()
            .map(|s| (s["path"].as_str().unwrap().to_owned(), s.clone()))
            .collect();
        let p = "RES0.INSTANCE0.";
        let at = |name: &str| &by_path[&format!("{p}{name}")];
        let (start, running) = (at("START"), at("RUNNING"));
        let entries = at("ENTRIES");
        let (idle_x, active_x) = (at("IDLE.X"), at("ACTIVE.X"));
        assert!(flags(idle_x) == ["sfc-step", "aux"] && idle_x["type"] == json!("BOOL"));
        assert_eq!(flags(at("ACTIVEMODE.Q")), ["sfc-action", "aux"]);
        assert_eq!(flags(at("IDLE.T")), ["aux"]);
        // The manual mode's index space: the ordinal among 'sfc-step' symbols.
        let step_syms: Vec<&Value> = symbols
            .iter()
            .filter(|s| flags(s).contains(&"sfc-step"))
            .collect();
        let index_of = |suffix: &str| {
            step_syms
                .iter()
                .position(|s| s["path"].as_str().unwrap().ends_with(suffix))
                .expect("the step is there")
        };
        let idle = index_of(".IDLE.X");
        let active = index_of(".ACTIVE.X");

        let state = |c: &mut Client| {
            let snap = regions(c);
            (
                snap.aux[offset(idle_x)],
                snap.aux[offset(active_x)],
                read_bool(&snap.pi, running),
                i16_at(&snap.pi, offset(entries)),
            )
        };

        assert!(ok(&activate(&mut c, "A", "cold")));
        // The module declares that a manual move runs the step's edge actions.
        assert_eq!(
            c.call("status", Value::Null)["sfc"],
            json!({"steps": 2, "manual": false, "edges": true})
        );
        assert!(ok(&step(&mut c, 30)));
        assert_eq!(state(&mut c), (1, 0, 0, 0));

        // A step is not moved under a chart that moves itself.
        let r = c.call("sfc", json!({"sets": [[active, true]]}));
        assert!(
            !ok(&r) && r["error"]["code"] == json!("STATE_CONFLICT"),
            "{r}"
        );

        // Held: the transition's condition is TRUE and it is not cleared.
        assert_eq!(
            c.call("sfc", json!({"manual": true}))["manual"],
            json!(true)
        );
        assert!(ok(&write_bool(&mut c, start, true)));
        assert!(ok(&step(&mut c, 30)));
        assert_eq!(state(&mut c), (1, 0, 0, 0), "a held chart moved on its own");

        // By hand: Active entered, Idle left. Active's N action runs, and
        // its P action twice.
        assert!(ok(
            &c.call("sfc", json!({"sets": [[active, true], [idle, false]]}))
        ));
        assert!(ok(&step(&mut c, 30)));
        assert_eq!(state(&mut c), (0, 1, 1, 2));
        // Its time is from that entry, not from the program's start.
        let aux = regions(&mut c).aux;
        let t = i64_at(&aux, offset(at("ACTIVE.T")));
        assert!(0 < t && t <= 30_000_000, "{t}");

        // Back by hand.
        assert!(ok(
            &c.call("sfc", json!({"sets": [[idle, true], [active, false]]}))
        ));
        assert!(ok(&step(&mut c, 30)));
        assert_eq!(state(&mut c), (1, 0, 0, 2));

        // Freed: `start` is still TRUE, and the chart goes on by itself.
        assert_eq!(
            c.call("sfc", json!({"manual": false}))["manual"],
            json!(false)
        );
        assert!(ok(&step(&mut c, 30)));
        assert_eq!(state(&mut c), (0, 1, 1, 4));
    });
}

#[test]
fn test_sfc_manual_mode_unsupported() {
    // A program without SFC reports steps=0 and refuses the sfc op - the
    // capability the Workbench keys the Manual control on.
    for_each_compiler(&[], |compiler| {
        let tmp = temporary_dir();
        let out = tmp.path().join("demo_switch.wasm");
        build_example("demo_switch.st", &out, compiler, "demo-switch", "0.1.0");
        let engine = scan_engine();
        let mut c = engine.client();
        assert!(ok(&load(&mut c, "A", &out)));
        assert!(ok(&activate(&mut c, "A", "cold")));
        assert_eq!(
            c.call("status", Value::Null)["sfc"],
            json!({"steps": 0, "manual": false, "edges": false})
        );
        let r = c.call("sfc", json!({"manual": true}));
        // NOT_SUPPORTED, the code spec/API.md §1 actually defines - so the
        // engineering server maps it to 501 instead of dropping through to
        // an unmapped 500, which would report an ordinary non-SFC program
        // as a fault.
        assert!(
            !ok(&r) && r["error"]["code"] == json!("NOT_SUPPORTED"),
            "{r}"
        );
    });
}

#[test]
fn test_fbd_language_pipeline() {
    // The FBD half of the graphical build payload, end to end. Unlike SFC,
    // matiec has NO FBD front-end - demo_fbd.st is the OUTPUT of our own
    // graph->ST generator (byte-for-byte what the Workbench emits for the
    // motor diagram; the "demo diagram parity" test in workbench
    // fbd-generate.test.ts guards the match). So this test is the one that
    // says the generator produces a program that RUNS, not merely one that
    // compiles: a seal-in latch and a timed block, driven on real hardware
    // semantics (spec/graphical-languages.md §5, §8 G1).
    for_each_compiler(&[], |compiler| {
        let tmp = temporary_dir();
        let out = tmp.path().join("demo_fbd.wasm");
        build_example("demo_fbd.st", &out, compiler, "demo-fbd", "0.1.0");

        let engine = scan_engine();
        let mut c = engine.client();
        assert!(ok(&load(&mut c, "A", &out)));
        let by_path = by_path(&mut c, "A");
        let start = &by_path["RES0.INSTANCE0.START"];
        let halt = &by_path["RES0.INSTANCE0.HALT"];
        let run = &by_path["RES0.INSTANCE0.RUN"];
        let warm = &by_path["RES0.INSTANCE0.WARM"];

        let read = |c: &mut Client| {
            let pi = regions(c).pi;
            (read_bool(&pi, run), read_bool(&pi, warm))
        };

        assert!(ok(&activate(&mut c, "A", "cold")));
        assert!(ok(&step(&mut c, 30)));
        assert_eq!(
            read(&mut c),
            (0, 0),
            "cold start: latch open, timer not elapsed"
        );

        // A momentary start SEALS IN: run stays true after start drops,
        // which is the whole point of the OR(start, run) feedback the
        // diagram draws.
        assert!(ok(&write_bool(&mut c, start, true)));
        assert!(ok(&step(&mut c, 30)));
        assert_eq!(read(&mut c).0, 1, "start closes the latch");
        assert!(ok(&write_bool(&mut c, start, false)));
        assert!(ok(&step(&mut c, 30)));
        assert_eq!(
            read(&mut c).0,
            1,
            "latch holds itself once start is released"
        );

        // T#2s on a T#10ms task: not yet elapsed after 30 scan cycles...
        assert_eq!(read(&mut c).1, 0, "TON has not elapsed yet");
        // ...and elapsed after 2s of simulated time. The scan engine runs
        // 1ms cycles and caps one `step` at MAX_STEP_CYCLES (1000), so 2s of
        // task time is three calls, not one.
        for _ in 0..3 {
            assert!(ok(&step(&mut c, 1000)));
        }
        assert_eq!(
            read(&mut c),
            (1, 1),
            "warm-up timer elapses while the latch is held"
        );

        // halt breaks the latch, and the timer follows its input back down.
        assert!(ok(&write_bool(&mut c, halt, true)));
        assert!(ok(&step(&mut c, 30)));
        assert_eq!(
            read(&mut c),
            (0, 0),
            "halt opens the latch and resets the timer"
        );
    });
}

#[test]
fn test_ld_language_pipeline() {
    // LADDER end to end. demo_ld.st is our own graph->ST generator's output
    // for a two-rung ladder (byte-parity guarded by the workbench's "demo
    // ladder parity" test) - matiec has no LD front-end either, so this is
    // the test that says the rungs RUN: a seal-in latch that holds after
    // the start contact opens, a normally-closed halt contact that breaks
    // it, and a rising-edge contact that pulses for exactly one scan
    // (spec/graphical-languages.md §2, §8 G4).
    for_each_compiler(&[], |compiler| {
        let tmp = temporary_dir();
        let out = tmp.path().join("demo_ld.wasm");
        build_example("demo_ld.st", &out, compiler, "demo-ld", "0.1.0");

        let engine = scan_engine();
        let mut c = engine.client();
        assert!(ok(&load(&mut c, "A", &out)));
        let by_path = by_path(&mut c, "A");
        let start = &by_path["RES0.INSTANCE0.START"];
        let halt = &by_path["RES0.INSTANCE0.HALT"];
        let jog = &by_path["RES0.INSTANCE0.JOG"];
        let motor = &by_path["RES0.INSTANCE0.MOTOR"];
        let pulsed = &by_path["RES0.INSTANCE0.PULSED"];

        let read = |c: &mut Client| {
            let pi = regions(c).pi;
            (read_bool(&pi, motor), read_bool(&pi, pulsed))
        };

        assert!(ok(&activate(&mut c, "A", "cold")));
        assert!(ok(&step(&mut c, 30)));
        assert_eq!(read(&mut c), (0, 0), "cold start: rung open");

        // --| |--+--|/|--( )--  : a momentary start SEALS IN through the
        // parallel branch that reads the coil's own variable.
        assert!(ok(&write_bool(&mut c, start, true)));
        assert!(ok(&step(&mut c, 30)));
        assert_eq!(read(&mut c).0, 1, "start closes the rung");
        assert!(ok(&write_bool(&mut c, start, false)));
        assert!(ok(&step(&mut c, 30)));
        assert_eq!(
            read(&mut c).0,
            1,
            "the seal-in branch holds the rung after start opens"
        );

        // The normally-closed halt contact breaks it - and because the
        // branch reads `motor`, it stays broken once halt releases.
        assert!(ok(&write_bool(&mut c, halt, true)));
        assert!(ok(&step(&mut c, 30)));
        assert_eq!(read(&mut c).0, 0, "NC halt contact opens the rung");
        assert!(ok(&write_bool(&mut c, halt, false)));
        assert!(ok(&step(&mut c, 30)));
        assert_eq!(read(&mut c).0, 0, "the latch does not re-arm by itself");

        // --|P|----( )-- : the synthesized R_TRIG pulses for ONE task tick
        // per press. Stepping one SCAN CYCLE at a time and watching for the
        // pulse (rather than stepping a fixed count and sampling) keeps this
        // independent of where the task's 10ms accumulator happens to sit -
        // the property under test is "it pulsed, once", not "it pulsed on
        // cycle N".
        let pulsed_within = |c: &mut Client, cycles: u32| {
            for _ in 0..cycles {
                assert!(ok(&step(c, 1)));
                if read(c).1 != 0 {
                    return true;
                }
            }
            false
        };

        assert!(ok(&write_bool(&mut c, jog, true)));
        assert!(
            pulsed_within(&mut c, 25),
            "|P| never pulsed on a rising input"
        );
        assert!(ok(&step(&mut c, 40))); // four task ticks later
        assert_eq!(read(&mut c).1, 0, "|P| pulses one tick, then clears");

        // Held high, it must NOT pulse again - that is the whole point of an
        // edge contact.
        assert!(!pulsed_within(&mut c, 40), "a held input pulsed twice");
        assert!(ok(&write_bool(&mut c, jog, false)));
        assert!(ok(&step(&mut c, 40)));
        assert!(ok(&write_bool(&mut c, jog, true)));
        assert!(
            pulsed_within(&mut c, 25),
            "a fresh press did not pulse again"
        );
    });
}

#[test]
fn test_real_to_int_links_and_rounds_half_to_even() {
    // matiec declares iec_lib_fmod and ships no definition, so REAL_TO_INT
    // - and every conversion built on it - failed at LINK on freestanding
    // wasm32 with "undefined symbol: iec_lib_fmod". Building this program
    // AT ALL is half the test; the values are the other half, because IEC
    // rounds half to EVEN and a truncating or round-half-away shim would
    // link fine and be quietly wrong.
    for_each_compiler(&[], |compiler| {
        let tmp = temporary_dir();
        let out = tmp.path().join("demo_real_to_int.wasm");
        build_example(
            "demo_real_to_int.st",
            &out,
            compiler,
            "real-to-int",
            "0.1.0",
        );

        let engine = scan_engine();
        let mut c = engine.client();
        assert!(ok(&load(&mut c, "A", &out)));
        assert!(ok(&activate(&mut c, "A", "cold")));
        assert!(ok(&step(&mut c, 10)));

        let symbols = by_path(&mut c, "A");
        let snap = regions(&mut c);
        let value = |name: &str| {
            i16_at(
                &snap.pi,
                offset(&symbols[&format!("RES0.INSTANCE0.{name}")]),
            )
        };

        assert_eq!(value("R_2_4"), 2, "2.4 should round down");
        assert_eq!(value("R_2_6"), 3, "2.6 should round up");
        assert_eq!(
            value("R_2_5"),
            2,
            "IEC rounds half to EVEN: 2.5 -> 2, not 3"
        );
        assert_eq!(value("R_3_5"), 4, "IEC rounds half to EVEN: 3.5 -> 4");
        assert_eq!(
            value("R_NEG"),
            -2,
            "half to even keeps the sign: -2.5 -> -2"
        );
        assert_eq!(value("R_BIG"), 5005, "512 * 10000 / 1023 = 5004.88 -> 5005");
    });
}

const AGGREGATE_RETAIN_ST: &str = "\
TYPE
  Inner : STRUCT a : INT; b : BOOL; END_STRUCT;
  Pt : STRUCT x : DINT; y : REAL; arr : ARRAY[1..2] OF INT; inn : Inner; END_STRUCT;
  Grid : ARRAY[1..2, 0..2] OF INT;
  Totals : ARRAY[0..1] OF LREAL;
END_TYPE
FUNCTION_BLOCK Fb
VAR RETAIN hist : ARRAY[-1..1] OF DINT; END_VAR
  hist[-1] := hist[-1] + 1;
END_FUNCTION_BLOCK
PROGRAM Main
VAR RETAIN
  g : Grid;
  p : Pt;
  pts : ARRAY[0..1] OF Pt;
END_VAR
VAR f : Fb; END_VAR
VAR_EXTERNAL gtot : Totals; END_VAR
  g[2,1] := g[2,1] + 1;
  p.inn.a := p.inn.a + 1;
  pts[1].arr[2] := pts[1].arr[2] + 2;
  gtot[1] := gtot[1] + 0.5;
  f();
END_PROGRAM
CONFIGURATION Config0
  VAR_GLOBAL RETAIN gtot : Totals; END_VAR
  RESOURCE Res0 ON PLC
    TASK task0(INTERVAL := T#10ms, PRIORITY := 0);
    PROGRAM instance0 WITH task0 : Main;
  END_RESOURCE
END_CONFIGURATION
";

/// A number of the type `sym` has, out of `region`, as f64 (the Python's
/// `fmt` table: INT, DINT, LREAL, REAL).
fn number(region: &[u8], sym: &Value) -> f64 {
    let at = offset(sym);
    match sym["type"].as_str().expect("a type") {
        "INT" => f64::from(i16_at(region, at)),
        "DINT" => f64::from(i32_at(region, at)),
        "LREAL" => f64_at(region, at),
        "REAL" => f64::from(f32_at(region, at)),
        other => panic!("no reader for {other}"),
    }
}

#[test]
fn test_retain_arrays_and_structures_survive_an_online_swap() {
    // matiec lists no array or structure and drops their RETAIN, so until
    // 2026-10-23 they were refused by name - and before that kept nothing,
    // silently. Now kept ELEMENT BY ELEMENT (matiec_retain::
    // retained_aggregate_fields): a 2-D array, a structure holding an array
    // and a structure, an array of structures, an array with a negative
    // lower bound inside a function block, and a global array - each
    // element an ordinary retained symbol, carried across an online swap by
    // path.
    for_each_compiler(&[], |compiler| {
        let tmp = temporary_dir();
        let src = tmp.path().join("agg.st");
        std::fs::write(&src, AGGREGATE_RETAIN_ST).unwrap();
        let out = tmp.path().join("agg.wasm");
        let r = build_text(&src, &out, compiler, &[]);
        assert!(r.status.success(), "{}", said(&r));

        let engine = scan_engine();
        let mut c = engine.client();
        assert!(ok(&load(&mut c, "A", &out)));
        assert!(ok(&load(&mut c, "B", &out)));
        let retained: HashMap<String, Value> = by_path(&mut c, "A")
            .into_iter()
            .filter(|(_, s)| flags(s).contains(&"retain"))
            .collect();
        let p = "RES0.INSTANCE0.";
        let watched: Vec<String> = [
            format!("{p}G[2,1]"),
            format!("{p}P.INN.A"),
            format!("{p}PTS[1].ARR[2]"),
            format!("{p}F.HIST[-1]"),
            "GTOT[1]".into(),
            format!("{p}G[1,0]"),
        ]
        .into();
        let mut retained_paths: Vec<&String> = retained.keys().collect();
        retained_paths.sort();
        for path in &watched {
            assert!(retained.contains_key(path), "{retained_paths:?}");
        }
        let of = &retained[&format!("{p}F.HIST[-1]")]["of"];
        // The type as declared (wasmplc-core/spec/abi.md): its spacing is the compiler's.
        assert_eq!(
            (
                of["path"].as_str().unwrap(),
                of["type"].as_str().unwrap().replace(' ', "")
            ),
            (
                format!("{p}F.HIST").as_str(),
                "ARRAY[-1..1]OFDINT".to_owned()
            )
        );

        let read = |c: &mut Client, path: &str| number(&regions(c).retain, &retained[path]);

        assert!(ok(&activate(&mut c, "A", "cold")));
        assert!(ok(&step(&mut c, 200))); // 20 ticks
        let before: Vec<f64> = watched.iter().map(|k| read(&mut c, k)).collect();
        assert_eq!(before, [20.0, 20.0, 40.0, 20.0, 10.0, 0.0], "{before:?}");

        let r = activate(&mut c, "B", "online");
        assert!(ok(&r), "{r}");
        let after: Vec<f64> = watched.iter().map(|k| read(&mut c, k)).collect();
        assert_eq!(after, before, "retained elements did not survive the swap");
        assert!(ok(&step(&mut c, 10))); // one tick more, on the new instance
        assert!(
            read(&mut c, &format!("{p}PTS[1].ARR[2]")) == 42.0 && read(&mut c, "GTOT[1]") == 10.5
        );
    });
}

#[test]
fn test_a_saved_retain_image_is_restored_by_path_at_a_cold_start() {
    // What the Linux comm engine does after a restart (spec/retain.md): the
    // program comes back cold, with the retain image its store last held -
    // {"symbols", "bytes"} - carried by path and type like an online
    // change. An entry the image does not have starts at its cold default
    // and is reported `added`; one the program no longer has is `dropped`.
    for_each_compiler(&[], |compiler| {
        let tmp = temporary_dir();
        let src = tmp.path().join("agg.st");
        std::fs::write(&src, AGGREGATE_RETAIN_ST).unwrap();
        let out = tmp.path().join("agg.wasm");
        let r = build_text(&src, &out, compiler, &[]);
        assert!(r.status.success(), "{}", said(&r));

        let engine = scan_engine();
        let mut c = engine.client();
        assert!(ok(&load(&mut c, "A", &out)));
        let retained: Vec<Value> = symbols(&mut c, "A")
            .into_iter()
            .filter(|s| flags(s).contains(&"retain"))
            .collect();
        let by_path: HashMap<String, Value> = retained
            .iter()
            .map(|s| (s["path"].as_str().unwrap().to_owned(), s.clone()))
            .collect();
        let p = "RES0.INSTANCE0.";
        assert!(ok(&activate(&mut c, "A", "cold")));
        assert!(ok(&step(&mut c, 200))); // 20 ticks

        let read = |c: &mut Client, path: &str| {
            let sym = &by_path[path];
            let retain = regions(c).retain;
            match sym["type"].as_str().unwrap() {
                "INT" => i64::from(i16_at(&retain, offset(sym))),
                "DINT" => i64::from(i32_at(&retain, offset(sym))),
                other => panic!("no reader for {other}"),
            }
        };
        let g21 = format!("{p}G[2,1]");
        let hist = format!("{p}F.HIST[-1]");

        let saved = regions(&mut c).retain;
        assert!(read(&mut c, &g21) == 20 && read(&mut c, &hist) == 20);

        // The image as a store keeps it - one entry missing from it, and one
        // the program does not have.
        let mut image_syms: Vec<Value> = retained
            .iter()
            .filter(|s| s["path"] != json!(hist))
            .cloned()
            .collect();
        image_syms.push(
            json!({"path": format!("{p}GONE"), "type": "INT", "offset": 0, "size": 2,
                               "flags": ["retain"]}),
        );
        let saved_hex: String = saved.iter().map(|b| format!("{b:02x}")).collect();
        let r = c.call(
            "activate",
            json!({"slot": "A", "mode": "cold",
                   "retain_image": {"symbols": image_syms, "bytes": saved_hex}}),
        );
        assert!(ok(&r), "{r}");
        assert_eq!(r["retain"]["added"], json!([hist]));
        assert_eq!(r["retain"]["dropped"], json!([format!("{p}GONE")]));
        assert_eq!(read(&mut c, &g21), 20, "the saved value was not restored");
        assert_eq!(
            read(&mut c, &hist),
            0,
            "an entry the image lacks starts cold"
        );

        // A plain cold activate still clears everything.
        assert!(ok(&activate(&mut c, "A", "cold")));
        assert_eq!(read(&mut c, &g21), 0);
    });
}

#[test]
fn test_what_cannot_be_kept_is_refused_by_name() {
    // A runtime carries 512 retained values across an online change, an
    // array counting each element - so an array past them is refused by
    // name, with what to do instead.
    for_each_compiler(&[], |compiler| {
        let tmp = temporary_dir();
        let src = tmp.path().join("project.st");
        std::fs::write(
            &src,
            concat!(
                "TYPE\n",
                "  Mode : (IDLE, RUNNING);\n",
                "END_TYPE\n",
                "PROGRAM Main\n",
                "VAR RETAIN\n",
                "  kept : DINT;\n",
                "  modes : ARRAY[0..3] OF Mode;\n",
                "  huge : ARRAY[0..999] OF INT;\n",
                "END_VAR\n",
                "  kept := kept + 1;\n",
                "END_PROGRAM\n",
                "CONFIGURATION Config0\n",
                "  RESOURCE Res0 ON PLC\n",
                "    TASK t(INTERVAL := T#10ms, PRIORITY := 0);\n",
                "    PROGRAM p0 WITH t : Main;\n",
                "  END_RESOURCE\n",
                "END_CONFIGURATION\n",
            ),
        )
        .unwrap();
        let result = build_text(&src, &tmp.path().join("x.wasm"), compiler, &[]);

        assert!(!result.status.success());
        let out = said(&result);
        // Named, with how many values it holds, and what to do.
        assert!(
            out.contains("HUGE") && out.contains("1000") && out.contains("512"),
            "{out}"
        );
        assert!(out.contains("Remove RETAIN"), "{out}");
        assert!(!out.contains("project_gen.st"), "{out}");
    });
}

#[test]
fn test_matiec_names_an_array_of_enumerations_it_cannot_keep() {
    // matiec has no layout for an enumeration: a RETAIN array of them is
    // refused at its own line, and a plain one is left unwatched by name.
    // iecf keeps and shows both.
    let Some(matiec) = only("matiec") else { return };
    let tmp = temporary_dir();
    let src = tmp.path().join("project.st");
    std::fs::write(
        &src,
        concat!(
            "TYPE\n",
            "  Mode : (IDLE, RUNNING);\n",
            "END_TYPE\n",
            "PROGRAM Main\n",
            "VAR RETAIN\n",
            "  kept : DINT;\n",
            "  modes : ARRAY[0..3] OF Mode;\n",
            "END_VAR\n",
            "  kept := kept + 1;\n",
            "END_PROGRAM\n",
            "CONFIGURATION Config0\n",
            "  RESOURCE Res0 ON PLC\n",
            "    TASK t(INTERVAL := T#10ms, PRIORITY := 0);\n",
            "    PROGRAM p0 WITH t : Main;\n",
            "  END_RESOURCE\n",
            "END_CONFIGURATION\n",
        ),
    )
    .unwrap();
    let result = build_text(&src, &tmp.path().join("x.wasm"), &matiec, &[]);
    assert!(!result.status.success());
    let out = said(&result);
    let want = format!(
        "{}:7: MODES: a RETAIN ARRAY[0..3] OF Mode cannot be kept - it holds an enumeration",
        src.display()
    );
    assert!(out.contains(&want), "{out}");
    assert!(!out.contains("project_gen.st"), "{out}");
}

#[test]
fn test_what_retain_does_keep_still_builds() {
    // Nothing matiec lists is refused: elementary values, a STRING, a
    // function block instance and VAR RETAIN inside one - and an array that
    // is not RETAIN, a RETAIN array in a comment, and one in a function
    // block nobody instantiates (nothing of it is listed, so nothing is
    // judged).
    for_each_compiler(&[], |compiler| {
        let tmp = temporary_dir();
        let src = tmp.path().join("project.st");
        std::fs::write(
            &src,
            concat!(
                "FUNCTION_BLOCK Counter\n",
                "VAR RETAIN kept : DINT; END_VAR\n",
                "  kept := kept + 1;\n",
                "END_FUNCTION_BLOCK\n",
                "FUNCTION_BLOCK Unused\n",
                "VAR RETAIN never : ARRAY[0..1] OF INT; END_VAR\n",
                "  never[0] := never[1];\n",
                "END_FUNCTION_BLOCK\n",
                "PROGRAM Main\n",
                "VAR RETAIN\n",
                "  n : DINT;\n",
                "  label : STRING;\n",
                "  t : TON;\n",
                "  c : Counter;\n",
                "  (* old : ARRAY[0..3] OF DINT; *)\n",
                "END_VAR\n",
                "VAR\n",
                "  scratch : ARRAY[0..3] OF DINT;\n",
                "END_VAR\n",
                "  n := n + 1;\n",
                "  c();\n",
                "END_PROGRAM\n",
                "CONFIGURATION Config0\n",
                "  RESOURCE Res0 ON PLC\n",
                "    TASK tk(INTERVAL := T#10ms, PRIORITY := 0);\n",
                "    PROGRAM p0 WITH tk : Main;\n",
                "  END_RESOURCE\n",
                "END_CONFIGURATION\n",
            ),
        )
        .unwrap();
        let result = build_text(&src, &tmp.path().join("x.wasm"), compiler, &[]);

        assert!(result.status.success(), "{}", said(&result));
    });
}

#[test]
fn test_a_retain_array_in_the_globals_file_is_kept() {
    // A RETAIN array in globals.gvl - by a named type, which a global array
    // takes (project_globals) - is kept element by element like any other.
    for_each_compiler(&[], |compiler| {
        let tmp = temporary_dir();
        let gvl = tmp.path().join("globals.gvl");
        std::fs::write(
            &gvl,
            "VAR_GLOBAL RETAIN\n    a : INT;\n    hist : History;\nEND_VAR\n",
        )
        .unwrap();
        let src = tmp.path().join("project.st");
        std::fs::write(
            &src,
            concat!(
                "TYPE History : ARRAY[0..9] OF REAL; END_TYPE\n",
                "PROGRAM main\n",
                "  a := a + 1;\n",
                "END_PROGRAM\n",
                "CONFIGURATION Config0\n",
                "    RESOURCE Res0 ON PLC\n",
                "        TASK t(INTERVAL := T#10ms, PRIORITY := 0);\n",
                "        PROGRAM p0 WITH t : main;\n",
                "    END_RESOURCE\n",
                "END_CONFIGURATION\n",
            ),
        )
        .unwrap();
        let out = tmp.path().join("x.wasm");
        let gvl_text = gvl.display().to_string();
        let result = build_text(&src, &out, compiler, &["--globals", &gvl_text]);

        assert!(result.status.success(), "{}", said(&result));
        let module = std::fs::read(&out).unwrap();
        let symbols = section_json(&module, "wasmplc.symbols");
        let kept: BTreeSet<&str> = symbols
            .as_array()
            .unwrap()
            .iter()
            .filter(|s| flags(s).contains(&"retain"))
            .map(|s| s["path"].as_str().unwrap())
            .collect();
        assert!(
            ["HIST[0]", "HIST[9]", "A"].iter().all(|p| kept.contains(p)),
            "{kept:?}"
        );
    });
}

const AGGREGATE_AUX_ST: &str = "\
TYPE
  Inner : STRUCT a : INT; b : BOOL; END_STRUCT;
  Pt : STRUCT x : DINT; arr : ARRAY[1..2] OF INT; inn : Inner; END_STRUCT;
  Totals : ARRAY[0..1] OF LREAL;
  Phase : (IDLE, RUN);
END_TYPE
FUNCTION_BLOCK Fb
VAR_INPUT cmd : ARRAY[0..1] OF BOOL; END_VAR
VAR_OUTPUT hist : ARRAY[-1..1] OF DINT; END_VAR
VAR secret : ARRAY[0..1] OF INT; END_VAR
  hist[-1] := hist[-1] + 1;
  secret[0] := 1;
END_FUNCTION_BLOCK
PROGRAM Main
VAR
  g : ARRAY[1..2, 0..2] OF INT;
  p : Pt;
  pts : ARRAY[0..1] OF Pt;
  big : ARRAY[0..9999] OF REAL;
  phases : ARRAY[0..1] OF Phase;
  out : LREAL;
END_VAR
VAR CONSTANT lut : ARRAY[0..1] OF INT := [3, 4]; END_VAR
VAR f : Fb; END_VAR
VAR_EXTERNAL gtot : Totals; END_VAR
  g[2,1] := g[2,1] + 1;
  p.inn.a := p.inn.a + 1;
  pts[1].arr[2] := pts[1].arr[2] + 2;
  gtot[1] := gtot[1] + 0.5;
  out := gtot[0] * 2.0;
  big[5] := INT_TO_REAL(lut[1]);
  f();
END_PROGRAM
CONFIGURATION Config0
  VAR_GLOBAL gtot : Totals; END_VAR
  RESOURCE Res0 ON PLC
    TASK task0(INTERVAL := T#10ms, PRIORITY := 0);
    PROGRAM instance0 WITH task0 : Main;
  END_RESOURCE
END_CONFIGURATION
";

#[test]
fn test_arrays_and_structures_that_are_not_retain_are_watched() {
    // matiec lists no array or structure, so until 2026-10-23 none that was
    // not RETAIN was a symbol - nothing could watch or write one. Now each
    // element is an aux symbol: a program's own, a function block's
    // interface, and a global. One too big for the region, and an array of
    // enumerations, are said by name and the program builds and runs as
    // before.
    for_each_compiler(&[], |compiler| {
        let tmp = temporary_dir();
        let src = tmp.path().join("agg.st");
        std::fs::write(&src, AGGREGATE_AUX_ST).unwrap();
        let out = tmp.path().join("agg.wasm");
        let r = build_text(&src, &out, compiler, &[]);
        assert!(r.status.success(), "{}", said(&r));
        // Too big for the region: said by name, and the program builds.
        let stderr = String::from_utf8_lossy(&r.stderr);
        assert!(
            stderr.contains("not watchable") && stderr.contains("INSTANCE0.BIG"),
            "{stderr}"
        );

        let engine = scan_engine();
        let mut c = engine.client();
        assert!(ok(&load(&mut c, "A", &out)));
        let aux: HashMap<String, Value> = by_path(&mut c, "A")
            .into_iter()
            .filter(|(_, s)| flags(s).contains(&"aux"))
            .collect();
        let p = "RES0.INSTANCE0.";
        let at = |path: &str| &aux[path];
        assert_eq!(flags(at(&format!("{p}F.CMD[1]"))), ["input", "aux"]);
        assert_eq!(flags(at(&format!("{p}F.HIST[-1]"))), ["output", "aux"]);
        assert_eq!(flags(at(&format!("{p}G[2,1]"))), ["aux"]);
        // Each says what it is an element of, which the Workbench folds it under.
        let of = &at(&format!("{p}PTS[1].ARR[2]"))["of"];
        // IEC names ignore case (6.1.2): the type's is the compiler's.
        assert_eq!(
            (
                of["path"].as_str().unwrap(),
                of["type"].as_str().unwrap().replace(' ', "").to_uppercase()
            ),
            (format!("{p}PTS").as_str(), "ARRAY[0..1]OFPT".to_owned())
        );
        assert_eq!(at("GTOT[1]")["of"]["path"], json!("GTOT"));
        assert!(at(&format!("{p}OUT")).get("of").is_none());
        // Too big for the region: left out whole. (A block's own VARs and a
        // CONSTANT array are shown where the compiler lists them - iecf does,
        // matiec does not.)
        let mut big: Vec<&String> = aux.keys().filter(|k| k.contains(".BIG")).collect();
        big.sort();
        assert!(big.is_empty(), "{big:?}");

        let read = |c: &mut Client, path: &str| number(&regions(c).aux, &aux[path]);

        assert!(ok(&activate(&mut c, "A", "cold")));
        assert!(ok(&step(&mut c, 200))); // 20 ticks
        let watched = [
            format!("{p}G[2,1]"),
            format!("{p}P.INN.A"),
            format!("{p}PTS[1].ARR[2]"),
            format!("{p}F.HIST[-1]"),
            "GTOT[1]".into(),
            format!("{p}G[1,0]"),
        ];
        let values: Vec<f64> = watched.iter().map(|k| read(&mut c, k)).collect();
        assert_eq!(values, [20.0, 20.0, 40.0, 20.0, 10.0, 0.0]);

        // Written by path, and the next scan acts on it.
        let sym = &aux["GTOT[0]"];
        let r = write(
            &mut c,
            vec![write_entry(
                offset(sym) as u64,
                &21.0f64.to_le_bytes(),
                "aux",
                None,
            )],
        );
        assert!(ok(&r), "{r}");
        assert!(ok(&step(&mut c, 10)));
        assert!(read(&mut c, "GTOT[0]") == 21.0 && read(&mut c, &format!("{p}OUT")) == 42.0);
    });
}

#[test]
fn test_an_element_names_its_arrays_type_as_declared() {
    // `of.type` is the type as declared (wasmplc-core/spec/abi.md): a named
    // array type by its name, which the Workbench shows.
    for_each_compiler(&[], |compiler| {
        let tmp = temporary_dir();
        let src = tmp.path().join("agg.st");
        std::fs::write(&src, AGGREGATE_AUX_ST).unwrap();
        let r = build_text(&src, &tmp.path().join("agg.wasm"), compiler, &[]);
        assert!(r.status.success(), "{}", said(&r));
        let module = std::fs::read(tmp.path().join("agg.wasm")).unwrap();
        let symbols = section_json(&module, "wasmplc.symbols");
        let gtot = symbols
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["path"] == json!("GTOT[1]"))
            .expect("GTOT[1] is a symbol");
        assert_eq!(
            gtot["of"]["type"].as_str().unwrap().to_uppercase(),
            "TOTALS"
        );
    });
}

const FB_RETAIN_ST: &str = "\
FUNCTION_BLOCK Counter
VAR
  count : DINT;
END_VAR
VAR RETAIN
  kept : DINT;
END_VAR
  count := count + 1;
  kept := kept + 1;
END_FUNCTION_BLOCK

PROGRAM Main
VAR RETAIN
  a : Counter;
  b : Counter;
  t : TON;
END_VAR
VAR
  plain : Counter;
END_VAR
  a();
  b();
  b();
  plain();
  t(IN := TRUE, PT := T#10s);
END_PROGRAM

CONFIGURATION Config0
  RESOURCE Res0 ON PLC
    TASK task0(INTERVAL := T#10ms, PRIORITY := 0);
    PROGRAM instance0 WITH task0 : Main;
  END_RESOURCE
END_CONFIGURATION
";

#[test]
fn test_retain_on_a_function_block_survives_an_online_swap() {
    // RETAIN on a function block failed to LINK until 2026-10-22: the
    // bridge addressed a member of an instance nested in a program as a C
    // global (`INSTANCE0__T`) that does not exist, and named every field by
    // its last segment, so two retained instances - each with an EN - could
    // not both be kept. A whole instance declared RETAIN (`a`, `b`, a TON),
    // and VAR RETAIN inside a function block whose instance is not
    // (`plain`), each carried across an online swap, member by member (Ed.3
    // 6.5.6.2; wasmplc-core/spec/abi.md).
    for_each_compiler(&[], |compiler| {
        let tmp = temporary_dir();
        let src = tmp.path().join("fb_retain.st");
        std::fs::write(&src, FB_RETAIN_ST).unwrap();
        let out = tmp.path().join("fb_retain.wasm");
        let built = build_text(&src, &out, compiler, &[]);
        assert!(built.status.success(), "{}", said(&built));

        let engine = scan_engine();
        let mut c = engine.client();
        assert!(ok(&load(&mut c, "A", &out)));
        assert!(ok(&load(&mut c, "B", &out)));
        let retained: HashMap<String, Value> = by_path(&mut c, "A")
            .into_iter()
            .filter(|(_, s)| flags(s).contains(&"retain"))
            .collect();
        let p = "RES0.INSTANCE0.";
        let mut retained_paths: Vec<&String> = retained.keys().collect();
        retained_paths.sort();
        for path in [
            "A.COUNT",
            "A.KEPT",
            "B.COUNT",
            "B.KEPT",
            "T.ET",
            "PLAIN.KEPT",
        ] {
            assert!(
                retained.contains_key(&format!("{p}{path}")),
                "{retained_paths:?}"
            );
        }
        assert!(!retained.contains_key(&format!("{p}PLAIN.COUNT"))); // its instance is not RETAIN

        let read = |c: &mut Client, path: &str| {
            i32_at(&regions(c).retain, offset(&retained[&format!("{p}{path}")]))
        };

        assert!(ok(&activate(&mut c, "A", "cold")));
        assert!(ok(&step(&mut c, 200))); // 10 ms task on a 1 ms engine -> 20 ticks
        let names = ["A.COUNT", "A.KEPT", "B.COUNT", "B.KEPT", "PLAIN.KEPT"];
        let before: Vec<(&str, i32)> = names.iter().map(|k| (*k, read(&mut c, k))).collect();
        assert_eq!(
            before,
            [
                ("A.COUNT", 20),
                ("A.KEPT", 20),
                ("B.COUNT", 40),
                ("B.KEPT", 40),
                ("PLAIN.KEPT", 20)
            ],
            "{before:?}"
        );

        let r = activate(&mut c, "B", "online");
        assert!(ok(&r), "{r}");
        let after: Vec<(&str, i32)> = names.iter().map(|k| (*k, read(&mut c, k))).collect();
        assert_eq!(
            after, before,
            "retained FB members did not survive the swap"
        );
        assert!(ok(&step(&mut c, 10))); // one more tick, on the new instance
        assert!(read(&mut c, "B.KEPT") == 42 && read(&mut c, "PLAIN.KEPT") == 21);
    });
}
