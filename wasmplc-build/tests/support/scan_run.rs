//! A built program run on the real scan engine, as the Python tests ran
//! it: conftest.py's `scan_engine` fixture, a protocol client, and the
//! small readers of a region the Python files each had (`_snap`, `_ns`,
//! `_string`, `_paused_at`, ...). Also test_py_debug.py's `debug_env`,
//! which the files of Python stepping share.
//!
//! The engine and its client are the toolchain's own
//! (`wasmplc_toolchain::scan_engine_client`, which says why it is not the
//! scan engine suite's), wrapped here the way a test wants them: what
//! fails panics, and a failing test shows what the engine said.
//!
//! Declared by a test file with
//! `#[path = "support/scan_run.rs"] mod scan_run;` beside `mod support;`.
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use wasmplc_toolchain::scan_engine_client::{self, ControlClient, EngineOptions};
pub use wasmplc_toolchain::scan_engine_client::{write_entry, Regions as ShmSnapshot};

use super::support::{mpy_environment, scan_engine_binary, toolchain_dir};

/// One control connection; a request that fails panics.
pub struct Client(ControlClient);

impl Client {
    /// One request and its answer, whatever `ok` says. `params` is a JSON
    /// object, or null for none.
    pub fn call(&mut self, cmd: &str, params: Value) -> Value {
        self.0
            .call(cmd, params)
            .unwrap_or_else(|why| panic!("`{cmd}`: {why}"))
    }
}

/// How a test's engine is started: `--dt-us 1000` and 2 s to bind (the
/// `scan_engine` fixture's) unless told.
pub struct EngineBuilder(EngineOptions);

impl EngineBuilder {
    /// `--dt-us <n>`; None passes none.
    pub fn dt_us(mut self, dt_us: Option<u32>) -> Self {
        self.0.dt_us = dt_us.map(u64::from);
        self
    }

    /// More arguments, after `--socket` and `--dt-us`.
    pub fn args<I, S>(mut self, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<OsString>,
    {
        self.0.args.extend(args.into_iter().map(Into::into));
        self
    }

    /// How long the engine has to create its control socket.
    pub fn ready_within(mut self, timeout: Duration) -> Self {
        self.0.ready_within = timeout;
        self
    }

    /// Starts it, or panics with why not.
    pub fn start(self) -> ScanEngine {
        let engine =
            scan_engine_client::ScanEngine::start(&self.0).unwrap_or_else(|why| panic!("{why}"));
        ScanEngine(engine)
    }
}

/// A running scan engine, stopped when dropped; when the test is failing,
/// what it said is printed - the part of the output libtest shows.
pub struct ScanEngine(scan_engine_client::ScanEngine);

impl ScanEngine {
    /// The engine built in wasmplc-runtime-linux; not built is a failure
    /// that says how (support's `scan_engine_binary`).
    pub fn builder() -> EngineBuilder {
        let mut options = EngineOptions::new(scan_engine_binary());
        options.ready_within = Duration::from_secs(2);
        EngineBuilder(options)
    }

    /// A control connection that wants the whole aux region (the `client`
    /// fixture).
    pub fn client(&self) -> Client {
        Client(
            self.0
                .connect()
                .unwrap_or_else(|why| panic!("connect {}: {why}", self.0.socket().display())),
        )
    }

    /// How it exited, once it has; None while it runs.
    pub fn poll(&mut self) -> Option<std::process::ExitStatus> {
        self.0.poll()
    }
}

impl Drop for ScanEngine {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!("----- scan_engine output -----\n{}", self.0.stop());
        }
    }
}

/// One seqlock-consistent read of the shared memory a `status` answer's
/// `shm` describes.
pub fn read_shm_consistent(shm: &Value) -> ShmSnapshot {
    scan_engine_client::read_shm_consistent(shm).unwrap_or_else(|why| panic!("{why}"))
}

/// A fresh scan engine on a socket of its own, `--dt-us 1000` (the
/// `scan_engine` fixture). Not built is a failure that says how, never a
/// skip.
pub fn start_engine() -> ScanEngine {
    ScanEngine::builder().start()
}

/// Whether an answer says `ok`.
pub fn ok(answer: &Value) -> bool {
    answer["ok"] == json!(true)
}

/// One request, asserting its answer is `ok`; the answer.
pub fn call_ok(client: &mut Client, cmd: &str, params: Value) -> Value {
    let answer = client.call(cmd, params);
    assert!(ok(&answer), "`{cmd}`: {answer}");
    answer
}

/// The symbols of `slot`, by path.
pub fn symbols_by_path(client: &mut Client, slot: &str) -> BTreeMap<String, Value> {
    let answer = client.call("symbols", json!({"slot": slot}));
    answer["symbols"]
        .as_array()
        .unwrap_or_else(|| panic!("no symbols: {answer}"))
        .iter()
        .map(|s| (s["path"].as_str().expect("a path").to_owned(), s.clone()))
        .collect()
}

/// The symbols of `slot`, by the last part of their path.
pub fn symbols_by_name(client: &mut Client, slot: &str) -> BTreeMap<String, Value> {
    symbols_by_path(client, slot)
        .into_iter()
        .map(|(path, s)| (path.rsplit('.').next().unwrap_or("").to_owned(), s))
        .collect()
}

/// `module` loaded into `slot`, asserting it loaded; the answer.
pub fn load(client: &mut Client, slot: &str, module: &Path) -> Value {
    let answer = client.call("load", json!({"slot": slot, "path": module}));
    assert!(ok(&answer), "{answer}");
    answer
}

/// `module` loaded into every slot of `slots`, and slot A's symbols by
/// path (test_iecf.py's `_loaded`).
pub fn loaded(
    engine: &ScanEngine,
    module: &Path,
    slots: &str,
) -> (Client, BTreeMap<String, Value>) {
    let mut client = engine.client();
    for slot in slots.chars() {
        load(&mut client, &slot.to_string(), module);
    }
    let by_path = symbols_by_path(&mut client, "A");
    (client, by_path)
}

/// One consistent read of the shared memory.
pub fn snap(client: &mut Client) -> ShmSnapshot {
    read_shm_consistent(&client.call("status", Value::Null)["shm"])
}

/// A symbol's offset in its region.
pub fn offset(symbol: &Value) -> usize {
    symbol["offset"]
        .as_u64()
        .unwrap_or_else(|| panic!("no offset: {symbol}")) as usize
}

/// A symbol's bit in its byte, when it is a bit.
pub fn bit(symbol: &Value) -> Option<u8> {
    symbol.get("bit").and_then(Value::as_u64).map(|b| b as u8)
}

/// The region a symbol is in, by its flags.
pub fn region_name(symbol: &Value) -> &'static str {
    let flags = symbol["flags"].as_array().cloned().unwrap_or_default();
    if flags.contains(&json!("retain")) {
        "retain"
    } else if flags.contains(&json!("aux")) {
        "aux"
    } else {
        "pi"
    }
}

/// The region of `snapshot` a symbol is in.
pub fn region_of<'a>(snapshot: &'a ShmSnapshot, symbol: &Value) -> &'a [u8] {
    match region_name(symbol) {
        "retain" => &snapshot.retain,
        "aux" => &snapshot.aux,
        _ => &snapshot.pi,
    }
}

fn bytes_at<const N: usize>(region: &[u8], at: usize) -> [u8; N] {
    region[at..at + N]
        .try_into()
        .expect("the value lies in the region")
}

pub fn i8_at(region: &[u8], symbol: &Value) -> i8 {
    i8::from_le_bytes(bytes_at(region, offset(symbol)))
}

pub fn i16_at(region: &[u8], symbol: &Value) -> i16 {
    i16::from_le_bytes(bytes_at(region, offset(symbol)))
}

pub fn u16_at(region: &[u8], symbol: &Value) -> u16 {
    u16::from_le_bytes(bytes_at(region, offset(symbol)))
}

pub fn i32_at(region: &[u8], symbol: &Value) -> i32 {
    i32::from_le_bytes(bytes_at(region, offset(symbol)))
}

pub fn f32_at(region: &[u8], symbol: &Value) -> f32 {
    f32::from_le_bytes(bytes_at(region, offset(symbol)))
}

pub fn f64_at(region: &[u8], symbol: &Value) -> f64 {
    f64::from_le_bytes(bytes_at(region, offset(symbol)))
}

/// A time out of a region: IEC's signed 64-bit nanoseconds.
pub fn ns(region: &[u8], symbol: &Value) -> i64 {
    assert_eq!(symbol["size"], json!(8), "{symbol}");
    i64::from_le_bytes(bytes_at(region, offset(symbol)))
}

/// A STRING[n] out of a region: its characters, then a zero byte.
pub fn string(region: &[u8], symbol: &Value) -> String {
    let size = symbol["size"].as_u64().expect("a size") as usize;
    let raw = &region[offset(symbol)..offset(symbol) + size];
    let text = raw.split(|&b| b == 0).next().unwrap_or(&[]);
    // latin-1: each byte its own code point.
    text.iter().map(|&b| b as char).collect()
}

/// A BOOL out of a region: its bit, or its byte not zero.
pub fn read_bool(region: &[u8], symbol: &Value) -> u8 {
    let byte = region[offset(symbol)];
    match bit(symbol) {
        Some(b) => (byte >> b) & 1,
        None => u8::from(byte != 0),
    }
}

/// A BOOL written into the image, at its bit when it is one.
pub fn write_bool(client: &mut Client, symbol: &Value, value: bool) -> Value {
    client.call(
        "write",
        json!({"writes": [write_entry(offset(symbol) as u64, &[u8::from(value)], "pi", bit(symbol))]}),
    )
}

/// Bytes written at a symbol's offset in `region`.
pub fn write_at(client: &mut Client, symbol: &Value, data: &[u8], region: &str) -> Value {
    client.call(
        "write",
        json!({"writes": [write_entry(offset(symbol) as u64, data, region, None)]}),
    )
}

/// Where the program stands stopped, waiting up to `timeout` for it to
/// stop (the debug files' `_paused_at`).
pub fn paused_at_within(client: &mut Client, timeout: Duration) -> Value {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        let status = client.call("status", Value::Null);
        if status["state"] == json!("PAUSE") && is_truthy(&status["debug"]["paused_at"]) {
            return status["debug"]["paused_at"].clone();
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("never stopped: {}", client.call("status", Value::Null));
}

/// [`paused_at_within`] with the Python's 3 s.
pub fn paused_at(client: &mut Client) -> Value {
    paused_at_within(client, Duration::from_secs(3))
}

/// A Python `or`'s test of a JSON value: null, false, 0, "", [] and {}
/// are false.
fn is_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

/// One step, and where it stopped: in the same tick the op says so; past
/// the tick's end the next one stops at its first statement.
pub fn step(client: &mut Client, how: &str) -> Value {
    let answer = client.call("dbg", json!({"step": how}));
    assert!(ok(&answer), "{answer}");
    if is_truthy(&answer["paused_at"]) {
        answer["paused_at"].clone()
    } else {
        paused_at(client)
    }
}

/// A resume, and where it stopped next.
pub fn resume(client: &mut Client) -> Value {
    let answer = client.call("dbg", json!({"resume": true}));
    assert!(ok(&answer), "{answer}");
    if is_truthy(&answer["paused_at"]) {
        answer["paused_at"].clone()
    } else {
        paused_at(client)
    }
}

/// The status once the engine is in `want`, waiting up to `timeout`.
pub fn wait_state(client: &mut Client, want: &str, timeout: Duration) -> Value {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        let status = client.call("status", Value::Null);
        if status["state"] == json!(want) {
            return status;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!(
        "never reached {want}: {}",
        client.call("status", Value::Null)["state"]
    );
}

/// Waits up to 3 s for RUN, then lets the program run 0.2 s - what the
/// debug files do after their last resume, before they count the ticks.
pub fn run_on_after_resume(client: &mut Client) {
    let deadline = Instant::now() + Duration::from_secs(3);
    while client.call("status", Value::Null)["state"] != json!("RUN") && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    std::thread::sleep(Duration::from_millis(200));
}

/// The node a module is run headless in: `$WASMPLC_NODE`, else `node` on
/// the PATH - as the graphical generator finds it. Not there is a
/// failure that says what to install.
pub fn node() -> PathBuf {
    wasmplc_toolchain::graphical::node_executable()
        .expect("node not found: install Node.js (https://nodejs.org) or set WASMPLC_NODE")
}

/// test_py_debug.py's `debug_env`: the debug additions on top of the
/// Python externals - the DEBUG embed tree (settrace compiled in, its own
/// qstr tables, so its own generated tree) - or why not, for the test to
/// skip as the Python did. Node to host the module is checked too, and
/// its absence is a failure ([`node`]), never a skip.
pub fn debug_environment() -> Result<Vec<(String, String)>, String> {
    let mut environment = mpy_environment()?;
    let debug_embed = std::env::var("WASMPLC_MPY_EMBED_DEBUG_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            toolchain_dir()
                .join("mpy")
                .join("debug")
                .join("micropython_embed")
        });
    if !debug_embed.join("py").is_dir() {
        return Err(
            "debug embed tree not generated (make -C wasmplc-toolchain/wasmplc-build/mpy/debug MPY_DIR=...)".into(),
        );
    }
    environment.push((
        "WASMPLC_MPY_EMBED_DEBUG_DIR".into(),
        debug_embed.to_string_lossy().into_owned(),
    ));
    node();
    Ok(environment)
}

/// test_py_debug.py's `_drive`: py_debug_drive.js run on `module` with
/// `scenario`, asserting it passed.
pub fn drive(scenario: &str, module: &Path) {
    let done = Command::new(node())
        .arg(toolchain_dir().join("tests").join("py_debug_drive.js"))
        .arg(scenario)
        .arg(module)
        .output()
        .expect("node runs");
    assert!(
        done.status.success(),
        "{scenario} failed:\n{}{}",
        String::from_utf8_lossy(&done.stdout),
        String::from_utf8_lossy(&done.stderr)
    );
    // "blinker: PASS", and for a replay build what its replays were.
    eprintln!("{}", String::from_utf8_lossy(&done.stdout).trim());
}

/// The `wasmplc.debug` section's JSON as the Python tests read it: the
/// bytes after the section's name, up to the first `}`.
pub fn debug_section_head(module: &[u8]) -> Value {
    let name = b"wasmplc.debug";
    let at = module
        .windows(name.len())
        .position(|w| w == name)
        .expect("the module has a wasmplc.debug section");
    let after = &module[at + name.len()..];
    let head = &after[..after.len().min(200)];
    let end = head
        .iter()
        .position(|&b| b == b'}')
        .expect("the section's JSON ends within 200 bytes");
    serde_json::from_slice(&head[..=end]).expect("the section's head is JSON")
}

/// Whether `needle` is anywhere in `haystack`.
pub fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

/// test_py_debug.py's Blink.py: a blink at 1 s, its lamp written on line
/// 6 (the drivers assert it).
pub const BLINK_PY: &str = "ticks = 0


def scan():
    global ticks
    io.LAMP = (ticks % 20) < 10
    ticks += 1
";

/// test_py_debug.py's io map: the lamp, one output channel.
pub const IO_MAP: &str = r#"{
  "version": 0,
  "buses": [ { "name": "gpio0", "kind": "gpio", "params": { "chip": "/dev/gpiochip0" } } ],
  "io_modules": [],
  "channels": [
    { "owner": "gpio0", "channel": "0", "direction": "output", "at": "%QX0.0", "label": "LAMP" }
  ]
}
"#;
