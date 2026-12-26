//! plctest - "pytest for your PLC program" (spec/languages.md §8.1), the
//! engine of ../plctest.py in Rust.
//!
//! Runs a built WasmPLC program headlessly and lets a test drive it:
//!
//! ```ignore
//! let mut plc = PlcProgram::build(Path::new("motor.st"), &BuildOptions::default())?;
//! plc.set("start", true)?;
//! plc.tick(1)?;
//! assert_eq!(plc.get("motor")?, true);
//!
//! plc.set("start", false)?;          // momentary button released
//! plc.tick(1)?;
//! assert_eq!(plc.get("motor")?, true); // the latch holds
//! ```
//!
//! FOR NOW THIS IS INTERNAL: the toolchain's own tests (and plccompare)
//! drive programs with it. The user feature is still ../plctest.py; "PLC
//! tests in the language the user picks" (the TODO) makes the engine below
//! one test-session command with a binding per language, and this is the
//! seed of its Rust binding, not that feature.
//!
//! WHICH RUNTIME, AND WHY IT MATTERS
//! ---------------------------------
//! spec/languages.md §8 sketched this as "WAMR's Python bindings, or any
//! wasm runtime". It is built on **scan_engine** instead - the real
//! controller binary, driven over its control socket
//! (wasmplc-runtime-linux/spec/scan-engine-protocol.md) - because a test is
//! only worth as much as the thing it runs against. Using the actual
//! runtime means CI exercises the same wasm engine, the same ABI, the same
//! process image and the same task scheduler the device will, with no
//! second implementation to drift out of sync.
//!
//! THE SCAN-ENGINE CLIENT IS THE TOOLCHAIN'S OWN: crate::scan_engine_client
//! (the Python reused wasmplc-runtime-linux/tests/protocol.py; why the Rust
//! does not take the scan engine suite's client is said there).
//!
//! BUILT PROGRAMS ARE KEPT between runs, in `$XDG_CACHE_HOME/wasmplc/plctest`
//! (else `~/.cache/wasmplc/plctest`), one folder for each key; a build not
//! used for a week is removed by the next new one.
//!
//! TIMING IS A ONE-WAY INSTRUMENT
//! ------------------------------
//! [`PlcProgram::timing`] and the two assertions read the runtime's own
//! scan-time distribution (scan-engine-protocol.md §3b), which is real: the
//! same histogram the device collects, from the same scans.
//!
//! But a test drives the program with `step`, which executes scans
//! synchronously on the control thread - back to back, with a warm cache,
//! no real-time pacing and no I/O interleaved. Those are conditions kinder
//! than production. So the numbers here are OPTIMISTIC, and that makes the
//! instrument one-way:
//!
//!   * A FAILURE IS CONCLUSIVE. A scan that does not fit its period even
//!     under ideal conditions will not fit on a device.
//!   * A PASS PROVES NOTHING ABOUT THE TARGET. Never report it as "this
//!     program meets its deadline"; only a measurement on the device does
//!     that.
//!
//! Jitter is deliberately NOT exposed: nothing is tick-driven under `step`,
//! so lateness there is undefined rather than merely unmeasured.
//!
//! TIME IS COUNTED IN TASK TICKS
//! -----------------------------
//! [`PlcProgram::tick`] advances exactly one execution of the program - not
//! one scan cycle. That distinction is the most common way a PLC test goes
//! quietly wrong: the scan engine runs a 1ms cycle while a task may run
//! every 10ms, so "step 1" often executes nothing at all, and "step 30" may
//! execute two or three times depending on where the accumulator happens to
//! sit. This module reads the real task interval out of the loaded module
//! and does the conversion, so a test says what it means.
//!
//! BUILDS RUN `wasmplc-build`, AND WHAT IT IS TOLD GOES ON ITS COMMAND: the
//! compiler, its paths and [`BuildOptions::environment`] are given to the
//! build's own process, never set in this one - tests run in parallel
//! threads. The environment given is also where the compiler is looked up
//! first (`WASMPLC_COMPILER`, `WASMPLC_MATIEC_*`; an empty value is unset,
//! as the Python's `os.environ.get(...) or` read it).
//!
//! # Public API
//!
//! - [`PlcTestError`]: `Harness(msg)` (the Python's `PlcTestError`) or
//!   `Fault(msg)` (`PlcFault`, the program trapped); `Display` is the
//!   message, [`PlcTestError::is_fault`].
//! - [`PlcValue`]: a decoded value - `Bool`, `Int(i128)`, `Real(f64)`,
//!   `Str`, `Time`, `Date`, `TimeOfDay`, `DateTime`, `Bytes`, `None`,
//!   `Other(Value)`; `==` is Python's (`PartialEq<bool>` is `is True`),
//!   [`PlcValue::python_str`], [`PlcValue::python_repr`]; `From` bool,
//!   integers, floats, strings and [`PlcValue::from_json`].
//! - [`ProgramOptions`] `{scan_engine, dt_us}` and [`BuildOptions`]
//!   `{compiler, matiec_bin, matiec_lib, io_map, config, py_debug,
//!   build_binary, environment, program}`.
//! - [`PlcProgram`]:
//!   - `new(wasm: &Path, &ProgramOptions) -> Result<PlcProgram, PlcTestError>`
//!   - `build(source: &Path, &BuildOptions) -> Result<PlcProgram, _>` (a
//!     file, a graphical document - its folder is the project - or a
//!     project folder), `build_project(dir: &Path, &BuildOptions)`
//!   - `get(name) -> Result<PlcValue, _>`, `set(name, impl Into<PlcValue>)`,
//!     `contains(name) -> bool`, `symbols() -> Vec<String>`,
//!     `snapshot() -> Result<IndexMap<String, PlcValue>, _>`
//!   - `tick(n: i64)`, `advance(seconds: f64)`, `interval_us()`, `state()`,
//!     `scan_count()`, `log(since)`, `reset()`, `close()`
//!   - `timing(reset: bool) -> Result<Value, _>`, `measure(ticks, warmup)`,
//!     `assert_fits(margin, ticks)`, `assert_no_slower_than(baseline,
//!     tolerance, ticks, update: Option<bool>)` (the assertions panic, as
//!     the Python's raised AssertionError)
//!   - `wasm() -> &Path`, `identity() -> &Value`; for plccompare:
//!     `symbol_table() -> Vec<&Value>` (every symbol, in the module's
//!     order), `regions() -> Result<Regions, _>` (one consistent read)
//! - [`decode`]`(region: &[u8], symbol: &Value) -> Result<PlcValue, _>`,
//!   [`region_of`]`(symbol: &Value) -> &'static str`,
//!   [`MAX_STEP_CYCLES`], [`Regions`].
//! - [`build_cache_artifacts`]`() -> Vec<PathBuf>`: what the build cache
//!   holds (the Python's `_BUILD_CACHE.values()`), [`find_build_binary`].

use std::collections::HashMap;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, UNIX_EPOCH};

use indexmap::IndexMap;
use serde_json::{json, Map, Value};
use wasmplc_modkit::python_text::{dumps_with, float_repr, python_repr, str_repr, Dumps};

use crate::graphical::{generate_project, is_graphical};
pub use crate::scan_engine_client::Regions;
use crate::scan_engine_client::{read_shm_consistent, ControlClient, EngineOptions, ScanEngine};

/// scan_engine caps one `step` request (scan-engine-protocol.md §2);
/// longer runs are chunked here rather than rejected, so a test can
/// advance minutes of program time without knowing the limit exists.
pub const MAX_STEP_CYCLES: i64 = 1000;

/// A duration, a date or a time (wasmplc-core/spec/abi.md §6) is IEC's
/// signed 64-bit nanoseconds. DATE and DT count from 1970, TOD from
/// midnight.
const TIME_TYPES: [&str; 4] = ["TIME", "DATE", "TOD", "DT"];

const MICROSECONDS_PER_DAY: i64 = 86_400_000_000;

// ---- errors ------------------------------------------------------------------

/// A problem with the program or the harness - never a failed assertion.
/// Returned loudly rather than a wrong value, so a broken setup can't read
/// as a passing test. `Fault` is the Python's `PlcFault`: the program
/// trapped, with the runtime's own trap text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlcTestError {
    Harness(String),
    Fault(String),
}

impl PlcTestError {
    fn new(message: impl Into<String>) -> PlcTestError {
        PlcTestError::Harness(message.into())
    }

    /// The program trapped (the Python's `PlcFault`).
    pub fn is_fault(&self) -> bool {
        matches!(self, PlcTestError::Fault(_))
    }

    /// The message, as `str(exc)`.
    pub fn message(&self) -> &str {
        match self {
            PlcTestError::Harness(message) | PlcTestError::Fault(message) => message,
        }
    }
}

impl fmt::Display for PlcTestError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.message())
    }
}

impl std::error::Error for PlcTestError {}

// ---- values ------------------------------------------------------------------

/// One variable's value, decoded by its declared IEC type - the Python
/// harness's `Any`. TIME is a span of microseconds (the Python's
/// timedelta), DATE a calendar day, TOD a time of day and DT a naive date
/// and time: the program clock moves in whole microseconds (matiec_glue.c,
/// `__CURRENT_TIME`), so the nanoseconds below one are dropped, as Python's
/// types dropped them.
#[derive(Debug, Clone)]
pub enum PlcValue {
    None,
    Bool(bool),
    Int(i128),
    Real(f64),
    Str(String),
    Bytes(Vec<u8>),
    Time {
        microseconds: i64,
    },
    Date {
        year: i64,
        month: u32,
        day: u32,
    },
    TimeOfDay {
        hour: u32,
        minute: u32,
        second: u32,
        microsecond: u32,
    },
    DateTime {
        year: i64,
        month: u32,
        day: u32,
        hour: u32,
        minute: u32,
        second: u32,
        microsecond: u32,
    },
    /// A JSON list or object, as a stimulus file may hold one: a BOOL
    /// takes it by its truth, a number refuses it.
    Other(Value),
}

impl PlcValue {
    /// A TIME of `milliseconds` (`timedelta(milliseconds=...)`).
    pub fn time_ms(milliseconds: i64) -> PlcValue {
        PlcValue::Time {
            microseconds: milliseconds * 1000,
        }
    }

    /// A JSON value as Python's `json.loads` gave it.
    pub fn from_json(value: &Value) -> PlcValue {
        match value {
            Value::Null => PlcValue::None,
            Value::Bool(b) => PlcValue::Bool(*b),
            Value::Number(n) => {
                if let Some(i) = n.as_i64() {
                    PlcValue::Int(i128::from(i))
                } else if let Some(u) = n.as_u64() {
                    PlcValue::Int(i128::from(u))
                } else {
                    PlcValue::Real(n.as_f64().unwrap_or(f64::NAN))
                }
            }
            Value::String(s) => PlcValue::Str(s.clone()),
            other => PlcValue::Other(other.clone()),
        }
    }

    /// Python's truth of the value (`if value:`).
    fn truth(&self) -> bool {
        match self {
            PlcValue::None => false,
            PlcValue::Bool(b) => *b,
            PlcValue::Int(i) => *i != 0,
            PlcValue::Real(f) => *f != 0.0,
            PlcValue::Str(s) => !s.is_empty(),
            PlcValue::Bytes(b) => !b.is_empty(),
            PlcValue::Time { microseconds } => *microseconds != 0,
            PlcValue::Date { .. } | PlcValue::TimeOfDay { .. } | PlcValue::DateTime { .. } => true,
            PlcValue::Other(Value::Array(items)) => !items.is_empty(),
            PlcValue::Other(Value::Object(items)) => !items.is_empty(),
            PlcValue::Other(_) => true,
        }
    }

    /// The value as a number, where Python's arithmetic takes it as one.
    fn as_number(&self) -> Option<Number> {
        match self {
            PlcValue::Bool(b) => Some(Number::Int(i128::from(*b))),
            PlcValue::Int(i) => Some(Number::Int(*i)),
            PlcValue::Real(f) => Some(Number::Real(*f)),
            _ => None,
        }
    }

    /// `str(value)`.
    pub fn python_str(&self) -> String {
        match self {
            PlcValue::Str(s) => s.clone(),
            PlcValue::Time { microseconds } => timedelta_str(*microseconds),
            PlcValue::Date { year, month, day } => format!("{year:04}-{month:02}-{day:02}"),
            PlcValue::TimeOfDay {
                hour,
                minute,
                second,
                microsecond,
            } => clock_str(*hour, *minute, *second, *microsecond),
            PlcValue::DateTime {
                year,
                month,
                day,
                hour,
                minute,
                second,
                microsecond,
            } => format!(
                "{year:04}-{month:02}-{day:02} {}",
                clock_str(*hour, *minute, *second, *microsecond)
            ),
            other => other.python_repr(),
        }
    }

    /// `repr(value)`.
    pub fn python_repr(&self) -> String {
        match self {
            PlcValue::None => "None".into(),
            PlcValue::Bool(true) => "True".into(),
            PlcValue::Bool(false) => "False".into(),
            PlcValue::Int(i) => i.to_string(),
            PlcValue::Real(f) => float_repr(*f),
            PlcValue::Str(s) => str_repr(s),
            PlcValue::Bytes(bytes) => bytes_repr(bytes),
            PlcValue::Time { microseconds } => timedelta_repr(*microseconds),
            PlcValue::Date { year, month, day } => format!("datetime.date({year}, {month}, {day})"),
            PlcValue::TimeOfDay {
                hour,
                minute,
                second,
                microsecond,
            } => format!(
                "datetime.time({})",
                clock_repr_fields(*hour, *minute, *second, *microsecond)
            ),
            PlcValue::DateTime {
                year,
                month,
                day,
                hour,
                minute,
                second,
                microsecond,
            } => {
                let mut fields = format!("{year}, {month}, {day}, {hour}, {minute}");
                if *second != 0 || *microsecond != 0 {
                    fields += &format!(", {second}");
                }
                if *microsecond != 0 {
                    fields += &format!(", {microsecond}");
                }
                format!("datetime.datetime({fields})")
            }
            PlcValue::Other(value) => python_repr(value),
        }
    }
}

#[derive(Clone, Copy)]
enum Number {
    Int(i128),
    Real(f64),
}

/// Python's `==` between two numbers: exact, an int against a float too.
fn numbers_equal(a: Number, b: Number) -> bool {
    match (a, b) {
        (Number::Int(x), Number::Int(y)) => x == y,
        (Number::Real(x), Number::Real(y)) => x == y,
        (Number::Int(i), Number::Real(f)) | (Number::Real(f), Number::Int(i)) => {
            f.is_finite() && f.fract() == 0.0 && (f as i128) == i && (i as f64) == f
        }
    }
}

/// Python's `==`: numbers by value (a bool is 0 or 1), the rest by kind
/// and content; NaN is equal to nothing.
impl PartialEq for PlcValue {
    fn eq(&self, other: &PlcValue) -> bool {
        if let (Some(a), Some(b)) = (self.as_number(), other.as_number()) {
            return numbers_equal(a, b);
        }
        match (self, other) {
            (PlcValue::None, PlcValue::None) => true,
            (PlcValue::Str(a), PlcValue::Str(b)) => a == b,
            (PlcValue::Bytes(a), PlcValue::Bytes(b)) => a == b,
            (PlcValue::Time { microseconds: a }, PlcValue::Time { microseconds: b }) => a == b,
            (PlcValue::Other(a), PlcValue::Other(b)) => a == b,
            (a @ PlcValue::Date { .. }, b @ PlcValue::Date { .. })
            | (a @ PlcValue::TimeOfDay { .. }, b @ PlcValue::TimeOfDay { .. })
            | (a @ PlcValue::DateTime { .. }, b @ PlcValue::DateTime { .. }) => {
                a.python_repr() == b.python_repr()
            }
            _ => false,
        }
    }
}

/// `value is True` / `value is False`: a BOOL that holds it, nothing else.
impl PartialEq<bool> for PlcValue {
    fn eq(&self, other: &bool) -> bool {
        matches!(self, PlcValue::Bool(b) if b == other)
    }
}

/// `value == n`, as Python compares a number.
impl PartialEq<i64> for PlcValue {
    fn eq(&self, other: &i64) -> bool {
        self.as_number()
            .is_some_and(|n| numbers_equal(n, Number::Int(i128::from(*other))))
    }
}

impl PartialEq<f64> for PlcValue {
    fn eq(&self, other: &f64) -> bool {
        self.as_number()
            .is_some_and(|n| numbers_equal(n, Number::Real(*other)))
    }
}

impl PartialEq<&str> for PlcValue {
    fn eq(&self, other: &&str) -> bool {
        matches!(self, PlcValue::Str(s) if s == other)
    }
}

impl From<bool> for PlcValue {
    fn from(value: bool) -> PlcValue {
        PlcValue::Bool(value)
    }
}

macro_rules! integer_values {
    ($($t:ty),*) => {$(
        impl From<$t> for PlcValue {
            fn from(value: $t) -> PlcValue {
                PlcValue::Int(i128::from(value))
            }
        }
    )*};
}
integer_values!(i8, i16, i32, i64, u8, u16, u32, u64, i128);

impl From<f64> for PlcValue {
    fn from(value: f64) -> PlcValue {
        PlcValue::Real(value)
    }
}

impl From<f32> for PlcValue {
    fn from(value: f32) -> PlcValue {
        PlcValue::Real(f64::from(value))
    }
}

impl From<&str> for PlcValue {
    fn from(value: &str) -> PlcValue {
        PlcValue::Str(value.to_owned())
    }
}

impl From<String> for PlcValue {
    fn from(value: String) -> PlcValue {
        PlcValue::Str(value)
    }
}

fn bytes_repr(bytes: &[u8]) -> String {
    let mut out = String::from("b'");
    for &b in bytes {
        match b {
            b'\\' => out.push_str("\\\\"),
            b'\'' => out.push_str("\\'"),
            b'\t' => out.push_str("\\t"),
            b'\n' => out.push_str("\\n"),
            b'\r' => out.push_str("\\r"),
            0x20..=0x7e => out.push(char::from(b)),
            _ => out.push_str(&format!("\\x{b:02x}")),
        }
    }
    out.push('\'');
    out
}

/// `str(timedelta)`: `[D day[s], ]H:MM:SS[.ffffff]`, days floored.
fn timedelta_str(microseconds: i64) -> String {
    let days = microseconds.div_euclid(MICROSECONDS_PER_DAY);
    let rest = microseconds.rem_euclid(MICROSECONDS_PER_DAY);
    let seconds = rest / 1_000_000;
    let micro = rest % 1_000_000;
    let mut out = String::new();
    if days != 0 {
        let plural = if days.abs() != 1 { "s" } else { "" };
        out += &format!("{days} day{plural}, ");
    }
    out += &format!(
        "{}:{:02}:{:02}",
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60
    );
    if micro != 0 {
        out += &format!(".{micro:06}");
    }
    out
}

/// `repr(timedelta)`: its non-zero fields, `datetime.timedelta(0)` for none.
fn timedelta_repr(microseconds: i64) -> String {
    let days = microseconds.div_euclid(MICROSECONDS_PER_DAY);
    let rest = microseconds.rem_euclid(MICROSECONDS_PER_DAY);
    let mut fields = Vec::new();
    if days != 0 {
        fields.push(format!("days={days}"));
    }
    if rest / 1_000_000 != 0 {
        fields.push(format!("seconds={}", rest / 1_000_000));
    }
    if rest % 1_000_000 != 0 {
        fields.push(format!("microseconds={}", rest % 1_000_000));
    }
    if fields.is_empty() {
        fields.push("0".into());
    }
    format!("datetime.timedelta({})", fields.join(", "))
}

fn clock_str(hour: u32, minute: u32, second: u32, microsecond: u32) -> String {
    let mut out = format!("{hour:02}:{minute:02}:{second:02}");
    if microsecond != 0 {
        out += &format!(".{microsecond:06}");
    }
    out
}

fn clock_repr_fields(hour: u32, minute: u32, second: u32, microsecond: u32) -> String {
    let mut fields = format!("{hour}, {minute}");
    if second != 0 || microsecond != 0 {
        fields += &format!(", {second}");
    }
    if microsecond != 0 {
        fields += &format!(", {microsecond}");
    }
    fields
}

/// The calendar day `days` after 1970-01-01 (proleptic Gregorian, as
/// Python's date).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = (day_of_year - (153 * month_index + 2) / 5 + 1) as u32;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    } as u32;
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

fn clock_of(microseconds_in_day: i64) -> (u32, u32, u32, u32) {
    let seconds = microseconds_in_day / 1_000_000;
    (
        (seconds / 3600) as u32,
        (seconds / 60 % 60) as u32,
        (seconds % 60) as u32,
        (microseconds_in_day % 1_000_000) as u32,
    )
}

// ---- symbols, decoding, encoding ------------------------------------------------

fn text_of<'a>(symbol: &'a Value, key: &str) -> &'a str {
    symbol.get(key).and_then(Value::as_str).unwrap_or("")
}

/// A symbol's integer field; a symbol without one is a broken module, and
/// the Python's KeyError: a panic that names it.
fn number_of(symbol: &Value, key: &str) -> usize {
    symbol
        .get(key)
        .and_then(Value::as_u64)
        .unwrap_or_else(|| panic!("symbol {symbol} has no {key}")) as usize
}

fn bit_of(symbol: &Value) -> Option<u32> {
    symbol.get("bit").and_then(Value::as_u64).map(|b| b as u32)
}

/// Which region a symbol lives in: `retain`, `aux`, or the process image.
pub fn region_of(symbol: &Value) -> &'static str {
    let flags: Vec<&str> = symbol
        .get("flags")
        .and_then(Value::as_array)
        .map(|flags| flags.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    if flags.contains(&"retain") {
        "retain"
    } else if flags.contains(&"aux") {
        "aux"
    } else {
        "pi"
    }
}

/// The bytes `region[at..at + N]`, as `struct.unpack_from` reads them; past
/// the region is what struct.error was in the Python, which nothing caught:
/// a panic.
fn bytes_at<const N: usize>(region: &[u8], at: usize, path: &str) -> [u8; N] {
    region
        .get(at..at + N)
        .and_then(|bytes| bytes.try_into().ok())
        .unwrap_or_else(|| {
            panic!(
                "{path}: {N} bytes at {at} are past the region's {}",
                region.len()
            )
        })
}

/// One symbol out of a region snapshot, by its declared IEC type - the
/// twin of the browser simulator's decodeValue().
pub fn decode(region: &[u8], symbol: &Value) -> Result<PlcValue, PlcTestError> {
    let offset = number_of(symbol, "offset");
    let declared = text_of(symbol, "type");
    let kind = declared.to_uppercase();
    let path = text_of(symbol, "path");
    if kind == "BOOL" {
        let byte = *region
            .get(offset)
            .unwrap_or_else(|| panic!("{path}: byte {offset} is past the region"));
        return Ok(PlcValue::Bool(match bit_of(symbol) {
            Some(bit) => (byte >> bit) & 1 == 1,
            None => byte != 0,
        }));
    }
    if TIME_TYPES.contains(&kind.as_str()) {
        let nanoseconds = i64::from_le_bytes(bytes_at::<8>(region, offset, path));
        return decode_time(&kind, nanoseconds, path);
    }
    if kind == "STRING" {
        // STRING[n]: its characters, then a zero byte, in n + 1 bytes. It is
        // read to the first zero and never past its own bytes - a corrupt
        // one must not read the next variable. One byte is one character
        // code, read as Latin-1 (wasmplc-core/spec/abi.md §6): `'$E9'` is
        // 'é'.
        let size = number_of(symbol, "size");
        let end = (offset + size.saturating_sub(1)).min(region.len());
        let raw = region.get(offset.min(end)..end).unwrap_or(&[]);
        let text = raw.split(|&b| b == 0).next().unwrap_or(&[]);
        return Ok(PlcValue::Str(text.iter().map(|&b| char::from(b)).collect()));
    }
    Ok(match kind.as_str() {
        "SINT" => PlcValue::Int(i128::from(i8::from_le_bytes(bytes_at(
            region, offset, path,
        )))),
        "USINT" | "BYTE" => PlcValue::Int(i128::from(u8::from_le_bytes(bytes_at(
            region, offset, path,
        )))),
        "INT" => PlcValue::Int(i128::from(i16::from_le_bytes(bytes_at(
            region, offset, path,
        )))),
        "UINT" | "WORD" => PlcValue::Int(i128::from(u16::from_le_bytes(bytes_at(
            region, offset, path,
        )))),
        "DINT" => PlcValue::Int(i128::from(i32::from_le_bytes(bytes_at(
            region, offset, path,
        )))),
        "UDINT" | "DWORD" => PlcValue::Int(i128::from(u32::from_le_bytes(bytes_at(
            region, offset, path,
        )))),
        "LINT" => PlcValue::Int(i128::from(i64::from_le_bytes(bytes_at(
            region, offset, path,
        )))),
        "ULINT" | "LWORD" => PlcValue::Int(i128::from(u64::from_le_bytes(bytes_at(
            region, offset, path,
        )))),
        "REAL" => PlcValue::Real(f64::from(f32::from_le_bytes(bytes_at(
            region, offset, path,
        )))),
        "LREAL" => PlcValue::Real(f64::from_le_bytes(bytes_at(region, offset, path))),
        _ => {
            return Err(PlcTestError::new(format!(
                "{path} is a {declared}, which this harness can't read yet \
                 - only the elementary types in wasmplc-core/spec/abi.md §6 are mapped"
            )))
        }
    })
}

/// The nanoseconds as a TIME (a span), a DATE, a TOD or a DT (a naive date
/// and time: there is no time zone), to the microsecond, as Python's
/// types resolved them: the microseconds are the nanoseconds floored.
fn decode_time(kind: &str, nanoseconds: i64, path: &str) -> Result<PlcValue, PlcTestError> {
    let microseconds = nanoseconds.div_euclid(1000);
    let days = microseconds.div_euclid(MICROSECONDS_PER_DAY);
    let in_day = microseconds.rem_euclid(MICROSECONDS_PER_DAY);
    match kind {
        "TIME" => Ok(PlcValue::Time { microseconds }),
        "DATE" => {
            let (year, month, day) = civil_from_days(days);
            Ok(PlcValue::Date { year, month, day })
        }
        "TOD" => {
            // A time of day from midnight of the first day there is: before
            // it is no day at all (Python's OverflowError); a day or more
            // on is that time of a later day.
            if microseconds < 0 {
                // Toward zero, so the two parts have one sign.
                let seconds = nanoseconds / 1_000_000_000;
                let rest = nanoseconds - seconds * 1_000_000_000;
                return Err(PlcTestError::new(format!(
                    "{path}: the {kind} holds {seconds} s + {rest} ns, which this \
                     harness's {kind} type cannot represent"
                )));
            }
            let (hour, minute, second, microsecond) = clock_of(in_day);
            Ok(PlcValue::TimeOfDay {
                hour,
                minute,
                second,
                microsecond,
            })
        }
        _ => {
            let (year, month, day) = civil_from_days(days);
            let (hour, minute, second, microsecond) = clock_of(in_day);
            Ok(PlcValue::DateTime {
                year,
                month,
                day,
                hour,
                minute,
                second,
                microsecond,
            })
        }
    }
}

/// The byte width and range of each integer type a write packs.
fn integer_format(kind: &str) -> Option<(usize, i128, i128)> {
    Some(match kind {
        "SINT" => (1, i128::from(i8::MIN), i128::from(i8::MAX)),
        "USINT" | "BYTE" => (1, 0, i128::from(u8::MAX)),
        "INT" => (2, i128::from(i16::MIN), i128::from(i16::MAX)),
        "UINT" | "WORD" => (2, 0, i128::from(u16::MAX)),
        "DINT" => (4, i128::from(i32::MIN), i128::from(i32::MAX)),
        "UDINT" | "DWORD" => (4, 0, i128::from(u32::MAX)),
        "LINT" => (8, i128::from(i64::MIN), i128::from(i64::MAX)),
        "ULINT" | "LWORD" => (8, 0, i128::from(u64::MAX)),
        _ => return None,
    })
}

/// The value's bytes, as the engineering server encodes a write
/// (server/src/variables.rs `Symbol::bytes_of`): the scan engine copies
/// bytes and never guesses a type from a number. Packed as Python's
/// `struct.pack` packs them: a whole number into a whole-number type only
/// (a bool is one), any number into a REAL.
fn encode(symbol: &Value, value: &PlcValue) -> Result<Vec<u8>, PlcTestError> {
    let kind = text_of(symbol, "type");
    let path = text_of(symbol, "path");
    if kind == "BOOL" {
        return Ok(vec![u8::from(value.truth())]);
    }
    let does_not_fit = || {
        PlcTestError::new(format!(
            "{path}: {} does not fit a {kind}",
            value.python_repr()
        ))
    };
    if let Some((width, low, high)) = integer_format(kind) {
        let Some(Number::Int(n)) = value.as_number() else {
            return Err(does_not_fit());
        };
        if n < low || n > high {
            return Err(does_not_fit());
        }
        return Ok(n.to_le_bytes()[..width].to_vec());
    }
    if kind == "REAL" || kind == "LREAL" {
        let real = match value.as_number() {
            Some(Number::Int(n)) => n as f64,
            Some(Number::Real(f)) => f,
            None => return Err(does_not_fit()),
        };
        if kind == "LREAL" {
            return Ok(real.to_le_bytes().to_vec());
        }
        let narrowed = real as f32;
        if narrowed.is_infinite() && !real.is_infinite() {
            // Python's OverflowError "float too large to pack with f
            // format", which nothing caught: said here as what it is.
            return Err(does_not_fit());
        }
        return Ok(narrowed.to_le_bytes().to_vec());
    }
    Err(PlcTestError::new(format!(
        "{path}: writing a {kind} is not supported yet - only BOOL and numbers"
    )))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

// ---- options -------------------------------------------------------------------

/// How a loaded program is run: the scan engine binary (else
/// `$WASMPLC_SCAN_BIN`, else the checkout's wasmplc-runtime-linux/
/// scan_engine) and its cycle, in microseconds.
#[derive(Clone, Debug)]
pub struct ProgramOptions {
    pub scan_engine: Option<PathBuf>,
    pub dt_us: u64,
}

impl Default for ProgramOptions {
    fn default() -> ProgramOptions {
        ProgramOptions {
            scan_engine: None,
            dt_us: 1000,
        }
    }
}

/// What a build is told (the Python's keyword arguments).
///
/// - `compiler`: the IEC compiler for this one build, over
///   `WASMPLC_COMPILER`, iecf unless said (plccompare builds one source with
///   each);
/// - `matiec_bin` / `matiec_lib`: matiec's paths, else `WASMPLC_MATIEC_DIR`
///   (or the explicit `WASMPLC_MATIEC_BIN` / `WASMPLC_MATIEC_LIB` pair);
/// - `io_map` / `config`: a single source file's io_map.json and
///   wasmplc.json;
/// - `py_debug`: the statement-stepping debug artifact (a project only);
/// - `build_binary`: `wasmplc-build`, else [`find_build_binary`];
/// - `environment`: added to the build's own environment, and read first
///   for the compiler's variables;
/// - `program`: how the built program is then run.
#[derive(Clone, Debug, Default)]
pub struct BuildOptions {
    pub compiler: Option<String>,
    pub matiec_bin: Option<String>,
    pub matiec_lib: Option<String>,
    pub io_map: Option<PathBuf>,
    pub config: Option<PathBuf>,
    pub py_debug: bool,
    pub build_binary: Option<PathBuf>,
    pub environment: Vec<(String, String)>,
    pub program: ProgramOptions,
}

impl BuildOptions {
    /// An environment variable as this build sees it: what `environment`
    /// gives it, else this process's; empty is unset.
    fn variable(&self, name: &str) -> Option<String> {
        let given = self
            .environment
            .iter()
            .rev()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.clone());
        given
            .or_else(|| std::env::var(name).ok())
            .filter(|value| !value.is_empty())
    }

    /// matiec's paths from the environment, as build's `matiec_env`.
    fn matiec_env(&self) -> (Option<String>, Option<String>) {
        let dir = self.variable("WASMPLC_MATIEC_DIR");
        let bin = self.variable("WASMPLC_MATIEC_BIN").or_else(|| {
            dir.as_ref()
                .map(|d| Path::new(d).join("iec2c").to_string_lossy().into_owned())
        });
        let lib = self.variable("WASMPLC_MATIEC_LIB").or_else(|| {
            dir.as_ref()
                .map(|d| Path::new(d).join("lib").to_string_lossy().into_owned())
        });
        (bin, lib)
    }

    /// What `wasmplc-build` is told of the IEC compiler: the one asked
    /// for, else the one `WASMPLC_COMPILER` names
    /// (wasmplc-core/spec/abi-revision.md §11), iecf unless said, as the
    /// build - and with matiec, its paths, which a build with it cannot do
    /// without. Another compiler is the build's to find, and to say is
    /// missing.
    fn compiler_flags(&self) -> Result<Vec<String>, PlcTestError> {
        let name = self
            .compiler
            .clone()
            .filter(|c| !c.is_empty())
            .or_else(|| self.variable("WASMPLC_COMPILER"))
            .unwrap_or_else(|| "iecf".into())
            .trim()
            .to_lowercase();
        if name != "matiec" {
            return Ok(vec!["--compiler".into(), name]);
        }
        let (env_bin, env_lib) = self.matiec_env();
        let bin = self
            .matiec_bin
            .clone()
            .filter(|b| !b.is_empty())
            .or(env_bin);
        let lib = self
            .matiec_lib
            .clone()
            .filter(|l| !l.is_empty())
            .or(env_lib);
        match (bin, lib) {
            (Some(bin), Some(lib)) => Ok(vec![
                "--compiler".into(),
                "matiec".into(),
                "--matiec-bin".into(),
                bin,
                "--matiec-lib".into(),
                lib,
            ]),
            _ => Err(PlcTestError::new(
                "matiec is not configured - set WASMPLC_MATIEC_DIR to your matiec \
                 checkout (wasmplc-toolchain/wasmplc-build/README.md; matiec is separately licensed and \
                 not vendored), or pass an already-built .wasm to PlcProgram(...)",
            )),
        }
    }
}

/// `wasmplc-build`, where the build runs it from: `$WASMPLC_BUILD_BIN`;
/// else beside the running binary (the compare command, installed or in
/// target/<profile>/), or one folder up (a test binary in
/// target/<profile>/deps/); else on PATH.
pub fn find_build_binary() -> Result<PathBuf, PlcTestError> {
    if let Some(named) = std::env::var_os("WASMPLC_BUILD_BIN").filter(|n| !n.is_empty()) {
        return Ok(PathBuf::from(named));
    }
    if let Ok(exe) = std::env::current_exe() {
        for folder in exe.ancestors().skip(1).take(2) {
            let candidate = folder.join("wasmplc-build");
            if candidate.is_file() {
                return Ok(candidate);
            }
        }
    }
    if let Some(path) = std::env::var_os("PATH") {
        if let Some(found) = std::env::split_paths(&path)
            .map(|dir| dir.join("wasmplc-build"))
            .find(|candidate| candidate.is_file())
        {
            return Ok(found);
        }
    }
    Err(PlcTestError::new(
        "wasmplc-build is not built - run `cargo build --release` in wasmplc-server, \
         or set $WASMPLC_BUILD_BIN",
    ))
}

/// Compiling with matiec costs seconds; a suite that builds the same
/// source in twenty tests should pay that once. Keyed by every input that
/// can change the artifact, including the source's mtime, so editing the
/// program mid-session cannot serve a stale build. What this process has
/// built or found, by key; the artifacts themselves are kept on disk
/// ([`cache_entry`]).
fn build_cache() -> &'static Mutex<HashMap<String, PathBuf>> {
    static CACHE: OnceLock<Mutex<HashMap<String, PathBuf>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// The artifacts the build cache holds.
pub fn build_cache_artifacts() -> Vec<PathBuf> {
    build_cache()
        .lock()
        .expect("the build cache")
        .values()
        .cloned()
        .collect()
}

fn mtime_ns(path: &Path) -> u128 {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos())
}

fn cache_key(parts: &[String], options: &BuildOptions, build_binary: &Path) -> String {
    // The environment and the binary are in the key too: a build told
    // another iecf is another artifact.
    let mut key = parts.join("\0");
    key += &format!("\0{}", build_binary.display());
    for (name, value) in &options.environment {
        key += &format!("\0{name}={value}");
    }
    // KEPT BETWEEN RUNS, so what can change between them without a word on
    // the command line is in the key too: each program named (the build
    // binary, a compiler's path in a flag or the environment) as it is on
    // disk, and the toolchain's own files the build reads (the glue C and
    // its headers, beside the binary's sources). A rebuilt iecf or
    // wasmplc-build, or an edited glue file, is another artifact.
    let named = std::iter::once(build_binary.to_string_lossy().into_owned())
        .chain(parts.iter().cloned())
        .chain(options.environment.iter().map(|(_, value)| value.clone()));
    for text in named {
        if let Some(identity) = file_identity(Path::new(&text)) {
            key += &format!("\0{text}@{identity}");
        }
    }
    let toolchain = crate::build::toolchain_dir();
    let newest_toolchain_file = std::fs::read_dir(&toolchain)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter(|entry| entry.path().is_file())
        .map(|entry| mtime_ns(&entry.path()))
        .max()
        .unwrap_or(0);
    key += &format!("\0{}@{newest_toolchain_file}", toolchain.display());
    key
}

/// A file's size and mtime, when `path` is one.
fn file_identity(path: &Path) -> Option<String> {
    let metadata = std::fs::metadata(path).ok().filter(|m| m.is_file())?;
    Some(format!("{}:{}", metadata.len(), mtime_ns(path)))
}

/// How long a kept build is kept unused before a new build removes it.
const KEPT_UNUSED_FOR: Duration = Duration::from_secs(7 * 24 * 3600);

/// Where built programs are kept: `$XDG_CACHE_HOME/wasmplc/plctest`, else
/// `~/.cache/wasmplc/plctest` - as this build would see the variables
/// ([`BuildOptions::environment`] first). A temporary folder made for each
/// build, never removed, left hundreds of folders in /tmp a test run (the
/// Python's `mkdtemp` did the same); one folder, reused, does not.
fn build_cache_root(options: &BuildOptions) -> PathBuf {
    let base = options
        .variable("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|base| base.is_absolute())
        .or_else(|| {
            options
                .variable("HOME")
                .map(|home| PathBuf::from(home).join(".cache"))
        })
        .unwrap_or_else(|| std::env::temp_dir().join("wasmplc-cache"));
    base.join("wasmplc").join("plctest")
}

/// The folder a build of `key` is kept in: one for each key, named by its
/// hash, under [`build_cache_root`].
fn cache_entry(options: &BuildOptions, key: &str) -> PathBuf {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(key.as_bytes());
    let name: String = digest[..16].iter().map(|b| format!("{b:02x}")).collect();
    build_cache_root(options).join(name)
}

/// A kept build, when there is one: marked used, so that it is not
/// removed as unused ([`remove_unused_entries`]).
fn kept_build(out: &Path) -> Option<PathBuf> {
    let file = std::fs::OpenOptions::new().append(true).open(out).ok()?;
    let _ = file.set_modified(std::time::SystemTime::now());
    Some(out.to_path_buf())
}

/// A folder of its own in `entry` for one build to work in. Of its own
/// because two builds of one key may run at once (threads of one test
/// run, or two runs): each writes its own files, and the module is then
/// moved into place whole ([`put_in_place`]). It is kept: a module may
/// name the files it was built from (a source map, a debug section).
fn work_folder(entry: &Path) -> Result<PathBuf, PlcTestError> {
    let cannot = |why: io::Error| {
        PlcTestError::new(format!(
            "the plctest build cache {}: {why}",
            entry.display()
        ))
    };
    if !entry.exists() {
        if let Some(root) = entry.parent() {
            remove_unused_entries(root);
        }
    }
    std::fs::create_dir_all(entry).map_err(cannot)?;
    tempfile::Builder::new()
        .prefix("build-")
        .tempdir_in(entry)
        .map(tempfile::TempDir::keep)
        .map_err(cannot)
}

/// The module a build made, moved to where the key's is kept: a rename,
/// so that a reader finds the whole module or none.
fn put_in_place(built: &Path, out: &Path) -> Result<(), PlcTestError> {
    std::fs::rename(built, out).map_err(|why| {
        PlcTestError::new(format!(
            "the plctest build cache: {} to {}: {why}",
            built.display(),
            out.display()
        ))
    })
}

/// Removes every kept build not used for [`KEPT_UNUSED_FOR`]: each edit of
/// a source is a key of its own, and a cache nobody empties only grows.
fn remove_unused_entries(root: &Path) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    let now = std::time::SystemTime::now();
    for entry in entries.filter_map(Result::ok) {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        // The folder's own time is when a build was last made in it; a
        // module's, when it was last used.
        let last_used = std::fs::read_dir(&path)
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .chain(std::iter::once(entry))
            .filter_map(|e| e.metadata().and_then(|m| m.modified()).ok())
            .max();
        let unused_for = last_used.and_then(|time| now.duration_since(time).ok());
        if unused_for.is_some_and(|age| age > KEPT_UNUSED_FOR) {
            let _ = std::fs::remove_dir_all(&path);
        }
    }
}

fn absolute(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| {
        std::env::current_dir()
            .map(|dir| dir.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    })
}

fn run_build(
    options: &BuildOptions,
    build_binary: &Path,
    args: &[String],
    what: &str,
) -> Result<(), PlcTestError> {
    let mut command = Command::new(build_binary);
    command.args(args);
    for (name, value) in &options.environment {
        command.env(name, value);
    }
    let done = command.output().map_err(|why| {
        PlcTestError::new(format!(
            "building {what} failed:\n{} does not run: {why}",
            build_binary.display()
        ))
    })?;
    if !done.status.success() {
        return Err(PlcTestError::new(format!(
            "building {what} failed:\n{}{}",
            String::from_utf8_lossy(&done.stdout),
            String::from_utf8_lossy(&done.stderr)
        )));
    }
    Ok(())
}

// ---- the program under test ------------------------------------------------------

/// A name's entry: one symbol (its index), or a short name two symbols
/// share, left ambiguous on purpose.
#[derive(Clone, Copy, PartialEq, Eq)]
enum NameEntry {
    Symbol(usize),
    Ambiguous,
}

/// A loaded, activated program under test. Dropping it stops the scan
/// engine.
pub struct PlcProgram {
    wasm: PathBuf,
    binary: PathBuf,
    // The client before the engine: a connection is closed before the
    // engine it is to is stopped.
    client: Option<ControlClient>,
    engine: Option<ScanEngine>,
    dt_us: u64,
    interval_cache: Option<i64>,
    activated: bool,
    identity: Value,
    symbols: Vec<Value>,
    by_name: HashMap<String, NameEntry>,
    paths: Vec<String>,
}

impl PlcProgram {
    /// Loads and cold-starts an already-built module.
    pub fn new(wasm: &Path, options: &ProgramOptions) -> Result<PlcProgram, PlcTestError> {
        let binary = options
            .scan_engine
            .clone()
            .or_else(|| {
                std::env::var_os("WASMPLC_SCAN_BIN")
                    .filter(|b| !b.is_empty())
                    .map(PathBuf::from)
            })
            .unwrap_or_else(default_scan_engine);
        if !wasm.exists() {
            return Err(PlcTestError::new(format!(
                "{} does not exist",
                wasm.display()
            )));
        }
        if !binary.exists() {
            return Err(PlcTestError::new(format!(
                "{} is not built - run wasmplc-runtime-linux/build.sh, \
                 or pass scan_engine=... / set $WASMPLC_SCAN_BIN",
                binary.display()
            )));
        }
        let mut program = PlcProgram {
            wasm: wasm.to_path_buf(),
            binary,
            client: None,
            engine: None,
            dt_us: options.dt_us,
            interval_cache: None,
            activated: false,
            identity: Value::Object(Map::new()),
            symbols: Vec::new(),
            by_name: HashMap::new(),
            paths: Vec::new(),
        };
        program.start_host()?;
        program.load()?;
        program.reset()?;
        Ok(program)
    }

    // -- lifecycle ---------------------------------------------------------

    fn start_host(&mut self) -> Result<(), PlcTestError> {
        let mut options = EngineOptions::new(&self.binary);
        options.dt_us = Some(self.dt_us);
        let engine =
            ScanEngine::start(&options).map_err(|why| PlcTestError::new(why.to_string()))?;
        let client = engine.connect().map_err(|why| {
            PlcTestError::new(format!("connect {}: {why}", engine.socket().display()))
        })?;
        self.engine = Some(engine);
        self.client = Some(client);
        Ok(())
    }

    fn load(&mut self) -> Result<(), PlcTestError> {
        let path = absolute(&self.wasm).to_string_lossy().into_owned();
        let loaded = self.call("load", json!({"slot": "A", "path": path}))?;
        self.identity = match loaded.get("identity") {
            Some(identity) if counts_as_true(identity) => identity.clone(),
            _ => Value::Object(Map::new()),
        };
        let answer = self.call("symbols", json!({"slot": "A"}))?;
        let symbols = answer
            .get("symbols")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        for (index, symbol) in symbols.into_iter().enumerate() {
            let path = text_of(&symbol, "path").to_owned();
            self.paths.push(path.clone());
            self.by_name
                .insert(path.to_uppercase(), NameEntry::Symbol(index));
            // Short name too, so a test says plc.get("start") instead of
            // RES0.INSTANCE0.START. A short name shared by two symbols is
            // left ambiguous on purpose - see symbol().
            let short = path.rsplit('.').next().unwrap_or("").to_uppercase();
            let entry = match self.by_name.get(&short) {
                Some(existing) if *existing != NameEntry::Symbol(index) => NameEntry::Ambiguous,
                _ => NameEntry::Symbol(index),
            };
            self.by_name.insert(short, entry);
            self.symbols.push(symbol);
        }
        Ok(())
    }

    /// Cold restart: re-initialize the program and clear retained values -
    /// what a power cycle does, and what each test wants at its start. Also
    /// clears a FAULT, so one trapping test doesn't poison the next.
    pub fn reset(&mut self) -> Result<(), PlcTestError> {
        self.call("stop", json!({}))?; // unconditional; cold activation requires STOP
        let started = if self.activated {
            self.call("reset", json!({"mode": "cold"})).map(|_| ())
        } else {
            self.call("activate", json!({"slot": "A", "mode": "cold"}))
                .map(|_| self.activated = true)
        };
        started.map_err(|why| {
            // A program whose init traps is REFUSED, not activated (a Python
            // module body that raised is the case that produces one). The
            // trap message alone says "unreachable"; the traceback is in the
            // log ring, and a test author reading a failure deserves the file
            // and line.
            let fault = self.python_fault().unwrap_or_else(|e| e.to_string());
            PlcTestError::new(format!("{why}\n{fault}"))
        })
    }

    /// Stops the scan engine; what Drop does.
    pub fn close(&mut self) {
        self.client = None;
        // Dropped, the engine is stopped and its folder removed.
        self.engine = None;
    }

    fn call(&mut self, cmd: &str, params: Value) -> Result<Value, PlcTestError> {
        let Some(client) = self.client.as_mut() else {
            return Err(PlcTestError::new(format!("{cmd}: the program is closed")));
        };
        let params = match params {
            Value::Object(params) => Value::Object(params),
            _ => Value::Null,
        };
        let answer = client
            .call(cmd, params)
            .map_err(|why| PlcTestError::new(format!("{cmd}: {why}")))?;
        if !answer.get("ok").is_some_and(counts_as_true) {
            let error = answer.get("error").filter(|e| counts_as_true(e));
            let code = error
                .and_then(|e| e.get("code"))
                .map_or_else(|| "?".to_owned(), python_str);
            let message = error
                .and_then(|e| e.get("message"))
                .map_or_else(|| python_repr(&answer), python_str);
            return Err(PlcTestError::new(format!("{cmd}: {code} {message}")));
        }
        Ok(answer)
    }

    // -- construction ------------------------------------------------------

    /// Compiles a source with the real toolchain, then loads it. Takes an
    /// `.st`/`.il` file, a graphical document (`.sfc`/`.fbd`/`.ld`, or a
    /// `.lblk` block program - its containing directory is treated as the
    /// project, since a diagram needs the project's task model and sibling
    /// POUs), or a project directory outright.
    pub fn build(source: &Path, options: &BuildOptions) -> Result<PlcProgram, PlcTestError> {
        if source.is_dir() {
            return PlcProgram::build_project(source, options);
        }
        if !source.exists() {
            return Err(PlcTestError::new(format!(
                "{} does not exist",
                source.display()
            )));
        }
        if is_graphical(source) {
            // A diagram is not independently buildable: its CONFIGURATION
            // comes from the project's wasmplc.json and its block catalog
            // from sibling POUs. Building the containing project is the
            // only thing that can be meant.
            let folder = source.parent().unwrap_or(Path::new("."));
            return PlcProgram::build_project(folder, options);
        }
        let flags = options.compiler_flags()?;
        let build_binary = match &options.build_binary {
            Some(binary) => binary.clone(),
            None => find_build_binary()?,
        };
        let mut parts = vec![
            absolute(source).to_string_lossy().into_owned(),
            mtime_ns(source).to_string(),
            options
                .io_map
                .as_ref()
                .map_or_else(String::new, |p| p.to_string_lossy().into_owned()),
            options
                .config
                .as_ref()
                .map_or_else(String::new, |p| p.to_string_lossy().into_owned()),
        ];
        parts.extend(flags.iter().cloned());
        let key = cache_key(&parts, options, &build_binary);
        let cached = build_cache()
            .lock()
            .expect("the build cache")
            .get(&key)
            .cloned();
        let stem = file_stem(source);
        let entry = cache_entry(options, &key);
        let kept = entry.join(format!("{stem}.wasm"));
        let out = match cached
            .filter(|out| out.exists())
            .or_else(|| kept_build(&kept))
        {
            Some(out) => out,
            None => {
                let built = work_folder(&entry)?.join(format!("{stem}.wasm"));
                let mut args = vec![
                    "st".to_owned(),
                    source.to_string_lossy().into_owned(),
                    "-o".into(),
                    built.to_string_lossy().into_owned(),
                ];
                args.extend(flags);
                args.extend(["--name".to_owned(), stem]);
                if let Some(io_map) = &options.io_map {
                    args.extend(["--io-map".to_owned(), io_map.to_string_lossy().into_owned()]);
                }
                if let Some(config) = &options.config {
                    args.extend(["--config".to_owned(), config.to_string_lossy().into_owned()]);
                }
                run_build(options, &build_binary, &args, &file_name(source))?;
                put_in_place(&built, &kept)?;
                kept
            }
        };
        build_cache()
            .lock()
            .expect("the build cache")
            .insert(key, out.clone());
        PlcProgram::new(&out, &options.program)
    }

    /// Builds a whole project directory - a project as plain files on disk:
    /// ST/IL sources, graphical documents, `io_map.json`, `wasmplc.json`.
    /// That is the layout an archive carries (POST /projects/import reads
    /// one).
    ///
    /// Graphical documents are generated to ST first, by running the
    /// Workbench's OWN generator under Node (crate::graphical) - one
    /// implementation, so a diagram cannot compile differently here than on
    /// screen. Requires Node; without it this fails and says so, rather
    /// than silently skipping the diagram.
    ///
    /// The ST files are then concatenated exactly as the build service does
    /// (matiec's iec2c takes one input file, while a project's POUs may
    /// legally span several), so what gets compiled is what a real build
    /// would compile.
    pub fn build_project(
        project_dir: &Path,
        options: &BuildOptions,
    ) -> Result<PlcProgram, PlcTestError> {
        if !project_dir.is_dir() {
            return Err(PlcTestError::new(format!(
                "{} is not a directory",
                project_dir.display()
            )));
        }
        let flags = options.compiler_flags()?;
        let build_binary = match &options.build_binary {
            Some(binary) => binary.clone(),
            None => find_build_binary()?,
        };

        // Cache on the whole directory's content, not one file's mtime: any
        // file in it can change what gets built.
        let mut stamp: Vec<(String, u128)> = std::fs::read_dir(project_dir)
            .map(|entries| {
                entries
                    .filter_map(Result::ok)
                    .filter(|e| e.path().is_file())
                    .map(|e| {
                        (
                            e.file_name().to_string_lossy().into_owned(),
                            mtime_ns(&e.path()),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        stamp.sort();
        let mut parts = vec![absolute(project_dir).to_string_lossy().into_owned()];
        parts.extend(stamp.iter().map(|(name, ns)| format!("{name}@{ns}")));
        parts.extend(flags.iter().cloned());
        parts.push(options.py_debug.to_string());
        let key = cache_key(&parts, options, &build_binary);
        let cached = build_cache()
            .lock()
            .expect("the build cache")
            .get(&key)
            .cloned();
        let name = file_name(project_dir);
        let entry = cache_entry(options, &key);
        let kept = entry.join(format!("{name}.wasm"));
        let out = match cached
            .filter(|out| out.exists())
            .or_else(|| kept_build(&kept))
        {
            Some(out) => out,
            None => {
                let payload = generate_project(project_dir)
                    .map_err(|why| PlcTestError::new(why.to_string()))?;
                let work = work_folder(&entry)?;
                let reserved = ["io_map.json", "wasmplc.json"];
                let st_sources: Vec<&str> = payload
                    .iter()
                    .filter(|(name, _)| {
                        !reserved.contains(&name.as_str()) && !name.ends_with(".py")
                    })
                    .map(|(_, content)| content.as_str())
                    .collect();
                let has_python = payload.iter().any(|(name, _)| name.ends_with(".py"));
                // Python-only projects are legal: the build generates the
                // reserved idle PROGRAM matiec's grammar requires.
                if st_sources.is_empty() && !has_python {
                    return Err(PlcTestError::new(format!(
                        "{} has no source files to build",
                        project_dir.display()
                    )));
                }
                let source_path = work.join("project.st");
                write_file(&source_path, &st_sources.join("\n\n"))?;
                let built = work.join(format!("{name}.wasm"));
                let mut args = vec![
                    "st".to_owned(),
                    source_path.to_string_lossy().into_owned(),
                    "-o".into(),
                    built.to_string_lossy().into_owned(),
                ];
                args.extend(flags);
                args.extend(["--name".to_owned(), name.clone()]);
                for (file, content) in &payload {
                    if reserved.contains(&file.as_str()) || file.ends_with(".py") {
                        // Python task files ride as --py (frozen to
                        // bytecode, never concatenated as ST) - same
                        // partition the build service applies
                        // (spec/languages.md §4).
                        let path = work.join(file);
                        write_file(&path, content)?;
                        let flag = match file.as_str() {
                            "io_map.json" => "--io-map",
                            "wasmplc.json" => "--config",
                            _ => "--py",
                        };
                        args.extend([flag.to_owned(), path.to_string_lossy().into_owned()]);
                    }
                }
                if options.py_debug {
                    // The statement-stepping debug artifact
                    // (spec/debugging.md 2b) - NOTE: scan engine refuses to
                    // load it, so a debug build is only useful to tests
                    // that drive the module some other way.
                    args.push("--py-debug".into());
                }
                run_build(options, &build_binary, &args, &name)?;
                put_in_place(&built, &kept)?;
                kept
            }
        };
        build_cache()
            .lock()
            .expect("the build cache")
            .insert(key, out.clone());
        PlcProgram::new(&out, &options.program)
    }

    /// The module this runs.
    pub fn wasm(&self) -> &Path {
        &self.wasm
    }

    /// The module's identity, as `load` answered it.
    pub fn identity(&self) -> &Value {
        &self.identity
    }

    // -- symbols -----------------------------------------------------------

    /// Every symbol's full path, sorted - for discovery from a failing
    /// test.
    pub fn symbols(&self) -> Vec<String> {
        let mut paths = self.paths.clone();
        paths.sort();
        paths
    }

    /// Every symbol, in the module's order (plccompare's table).
    pub fn symbol_table(&self) -> Vec<&Value> {
        self.paths
            .iter()
            .map(|path| self.symbol_by_key(&path.to_uppercase()))
            .collect()
    }

    /// The entry under an upper-case name; an ambiguous one is not a
    /// symbol (the Python's KeyError).
    fn symbol_by_key(&self, key: &str) -> &Value {
        match self.by_name.get(key) {
            Some(NameEntry::Symbol(index)) => &self.symbols[*index],
            _ => panic!("{key} is not one symbol in this program"),
        }
    }

    fn symbol(&self, name: &str) -> Result<&Value, PlcTestError> {
        let upper = name.to_uppercase();
        let mut entry = self.by_name.get(&upper).copied();
        if entry.is_none() && name.contains('.') {
            // A full path written before wasmplc-2 began with the
            // configuration's name (wasmplc-core/spec/abi.md §4): read
            // without it.
            let rest = upper.split_once('.').map_or("", |(_, rest)| rest);
            entry = self.by_name.get(rest).copied();
        }
        let sorted = self.symbols();
        match entry {
            None => {
                let near: Vec<&str> = sorted
                    .iter()
                    .filter(|p| p.to_uppercase().contains(&upper))
                    .map(String::as_str)
                    .collect();
                let hint = if near.is_empty() {
                    sorted.iter().take(8).map(String::as_str).collect()
                } else {
                    near
                };
                Err(PlcTestError::new(format!(
                    "no symbol \"{name}\" in this program - did you mean: {}",
                    hint.join(", ")
                )))
            }
            Some(NameEntry::Ambiguous) => {
                let matches: Vec<&str> = sorted
                    .iter()
                    .filter(|p| p.to_uppercase().rsplit('.').next() == Some(upper.as_str()))
                    .map(String::as_str)
                    .collect();
                Err(PlcTestError::new(format!(
                    "\"{name}\" is ambiguous - {} both end in it; use the full path",
                    matches.join(" and ")
                )))
            }
            Some(NameEntry::Symbol(index)) => Ok(&self.symbols[index]),
        }
    }

    /// Whether the program has the name (`name in plc`).
    pub fn contains(&self, name: &str) -> bool {
        let key = name.to_uppercase();
        self.by_name.contains_key(&key)
            || key
                .split_once('.')
                .is_some_and(|(_, rest)| self.by_name.contains_key(rest))
    }

    /// A variable's value (`plc[name]`).
    pub fn get(&mut self, name: &str) -> Result<PlcValue, PlcTestError> {
        let symbol = self.symbol(name)?.clone();
        let regions = self.regions()?;
        decode(regions.region(region_of(&symbol)), &symbol)
    }

    /// Writes a variable (`plc[name] = value`).
    pub fn set(&mut self, name: &str, value: impl Into<PlcValue>) -> Result<(), PlcTestError> {
        let symbol = self.symbol(name)?.clone();
        // EVERY VARIABLE TAKES A WRITE, the way an operator's setpoint does
        // on any PLC (wasmplc-core/spec/abi.md §5c): one with no address
        // through the program itself, so the next scan uses it instead of
        // publishing the old value over it. What a function block then does
        // with a written pin is the block's own logic, as on any PLC.
        let data = encode(&symbol, &value.into())?;
        let mut write = Map::new();
        write.insert("region".into(), json!(region_of(&symbol)));
        write.insert("offset".into(), symbol["offset"].clone());
        write.insert("size".into(), json!(data.len()));
        write.insert("bytes".into(), json!(hex(&data)));
        if let Some(bit) = bit_of(&symbol) {
            write.insert("bit".into(), json!(bit)); // a byte-wide write would clobber 7 siblings
        }
        self.call("write", json!({"writes": [Value::Object(write)]}))?;
        Ok(())
    }

    // -- timing ------------------------------------------------------------
    //
    // Read the module doc before using these: measurements taken under
    // `step` are optimistic, so a failure is conclusive and a pass is not
    // proof the program fits on a device.

    /// The runtime's scan-time window: `execution` (min/max/mean and
    /// p50/p99/p99.9, all in microseconds), `scans`, `interval_us`.
    /// `reset` starts a fresh window first, which is how a test measures
    /// one phase of a program rather than everything since it was
    /// activated.
    pub fn timing(&mut self, reset: bool) -> Result<Value, PlcTestError> {
        let mut window = if reset {
            self.call("perf", json!({"reset": true}))?
        } else {
            self.call("perf", json!({}))?
        };
        if let Value::Object(fields) = &mut window {
            fields.shift_remove("jitter"); // undefined under `step` - see the module doc
        }
        Ok(window)
    }

    /// Runs `ticks` executions and returns the window for exactly those.
    /// `warmup` ticks run first and are thrown away with the window (20 is
    /// the Python's default): the first executions of a program pay for
    /// cold caches and lazily touched pages, and charging them to a
    /// steady-state measurement is how a threshold ends up tuned to the
    /// wrong thing.
    pub fn measure(&mut self, ticks: i64, warmup: i64) -> Result<Value, PlcTestError> {
        if warmup != 0 {
            self.tick(warmup)?;
        }
        self.call("perf", json!({"reset": true}))?;
        self.tick(ticks)?;
        self.timing(false)
    }

    /// Asserts every scan fits `margin` x the task period (0.5 and 200 ticks
    /// are the Python's defaults); panics, as an assertion, when one does
    /// not. The one-way bound: under `step` the program runs in easier
    /// conditions than a device gives it, so failing here means it cannot
    /// fit at all. Returns the window, so a test can log it.
    pub fn assert_fits(&mut self, margin: f64, ticks: i64) -> Result<Value, PlcTestError> {
        if !(0.0 < margin && margin <= 1.0) {
            return Err(PlcTestError::new(format!(
                "margin must be in (0, 1], got {}",
                float_repr(margin)
            )));
        }
        let window = self.measure(ticks, 20)?;
        let interval = window.get("interval_us").cloned().unwrap_or(Value::Null);
        let budget_us = as_f64(&interval) * margin;
        let worst = window["execution"]["max_us"].clone();
        if as_f64(&worst) > budget_us {
            panic!(
                "worst scan {} us exceeds {} of the {} us period ({} us) over {} scans - \
                 and this ran under `step`, which is kinder than a device",
                python_str(&worst),
                percent(margin),
                python_str(&interval),
                fixed(budget_us, 0),
                python_str(window.get("scans").unwrap_or(&Value::Null)),
            );
        }
        Ok(window)
    }

    /// Asserts the program is no more than `tolerance` slower than a
    /// recorded baseline (0.25 and 200 ticks are the Python's defaults) -
    /// the durable form, because it compares this device with itself.
    ///
    /// Comparison is on the MEAN, which is not the obvious choice and is
    /// forced by resolution: the runtime reports scan durations in whole
    /// microseconds, so a ladder scan that really costs 0.4 us reports 0 or
    /// 1 and a minimum-based comparison is quantization noise with a ratio
    /// taken of it. The mean is a sum over hundreds of scans, so it has
    /// sub-microsecond resolution by construction. The warm-up discard in
    /// measure() is what keeps a cold cache out of it.
    ///
    /// `tolerance` defaults to 25%: the runtime's histogram is exact to
    /// ~12%, and a bound tighter than the instrument fails on itself.
    ///
    /// Missing baseline: written, and the test passes with a message - the
    /// first run records rather than fails. Refresh a stale one
    /// deliberately with `update: Some(true)` or PLCTEST_UPDATE_BASELINE=1
    /// (`None` reads it); never let a slow change quietly rewrite its own
    /// bar.
    pub fn assert_no_slower_than(
        &mut self,
        baseline: &Path,
        tolerance: f64,
        ticks: i64,
        update: Option<bool>,
    ) -> Result<Value, PlcTestError> {
        let update = update
            .unwrap_or_else(|| std::env::var("PLCTEST_UPDATE_BASELINE").as_deref() == Ok("1"));
        let window = self.measure(ticks, 20)?;
        let now_value = window["execution"]["mean_us"].clone();
        let now = as_f64(&now_value);

        if update || !baseline.exists() {
            let existed = baseline.exists();
            if let Some(parent) = baseline.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|why| PlcTestError::new(format!("{}: {why}", parent.display())))?;
            }
            let mut record = Map::new();
            record.insert("mean_us".into(), now_value.clone());
            record.insert("ticks".into(), json!(ticks));
            record.insert(
                "scans".into(),
                window.get("scans").cloned().unwrap_or(Value::Null),
            );
            let text = dumps_with(
                &Value::Object(record),
                Dumps {
                    indent: Some(2),
                    ..Dumps::default()
                },
            );
            write_file(baseline, &format!("{text}\n"))?;
            println!(
                "plctest: {} baseline {} at {} us",
                if existed { "updated" } else { "recorded" },
                baseline.display(),
                fixed(now, 3)
            );
            return Ok(window);
        }

        let text = std::fs::read_to_string(baseline)
            .map_err(|why| PlcTestError::new(format!("{}: {why}", baseline.display())))?;
        let recorded: Value = serde_json::from_str(&text)
            .map_err(|why| PlcTestError::new(format!("{}: {why}", baseline.display())))?;
        let was = recorded
            .get("mean_us")
            .or_else(|| recorded.get("min_us"))
            .map_or(0.0, as_f64);
        if was <= 0.0 {
            return Ok(window);
        }
        let change = (now - was) / was;
        if change > tolerance {
            panic!(
                "mean scan {} us against a {} us baseline - {} slower, over the {} tolerance \
                 ({}). Re-record with PLCTEST_UPDATE_BASELINE=1 if the change is intended",
                fixed(now, 3),
                fixed(was, 3),
                percent(change),
                percent(tolerance),
                baseline.display()
            );
        }
        Ok(window)
    }

    /// Every symbol's current value at ONE instant, by full path. A test
    /// asserting on several variables at once wants them from the same
    /// scan, which repeated `get`s cannot promise.
    pub fn snapshot(&mut self) -> Result<IndexMap<String, PlcValue>, PlcTestError> {
        let regions = self.regions()?;
        let mut out = IndexMap::new();
        for path in &self.paths {
            let symbol = self.symbol_by_key(&path.to_uppercase());
            out.insert(
                path.clone(),
                decode(regions.region(region_of(symbol)), symbol)?,
            );
        }
        Ok(out)
    }

    /// One consistent read of the three regions.
    pub fn regions(&mut self) -> Result<Regions, PlcTestError> {
        let status = self.call("status", json!({}))?;
        read_shm_consistent(status.get("shm").unwrap_or(&Value::Null))
            .map_err(|why| PlcTestError::new(why.to_string()))
    }

    // -- time --------------------------------------------------------------

    /// The program's tick period: its fastest task's interval, which every
    /// other task's is a multiple of. Falls back to the scan period for
    /// modules that carry no task metadata.
    pub fn interval_us(&mut self) -> Result<i64, PlcTestError> {
        if let Some(interval) = self.interval_cache {
            return Ok(interval);
        }
        let status = self.call("status", json!({}))?;
        let interval = status
            .get("tasks")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|task| task.get("interval_us").and_then(Value::as_i64))
            .filter(|&interval| interval != 0)
            .min()
            .unwrap_or(self.dt_us as i64);
        self.interval_cache = Some(interval);
        Ok(interval)
    }

    fn step(&mut self, mut cycles: i64) -> Result<(), PlcTestError> {
        while cycles > 0 {
            let chunk = cycles.min(MAX_STEP_CYCLES);
            self.call("step", json!({"cycles": chunk}))?;
            cycles -= chunk;
            if self.state()? == "FAULT" {
                let trap = self.last_trap()?;
                return Err(PlcTestError::Fault(format!(
                    "the program trapped and is in FAULT: {trap}"
                )));
            }
        }
        Ok(())
    }

    /// Runs the program `n` times. This is the unit a PLC test thinks in:
    /// one tick is one execution of the task, whatever cycle period the
    /// scan engine underneath happens to use.
    pub fn tick(&mut self, n: i64) -> Result<(), PlcTestError> {
        if n < 1 {
            return Err(PlcTestError::new(format!("tick(n) needs n >= 1, got {n}")));
        }
        let ratio = self.interval_us()? as f64 / self.dt_us as f64;
        let per_tick = (ratio.round_ties_even() as i64).max(1);
        self.step(per_tick * n)
    }

    /// Advances `seconds` of program time - what a TON test needs. Rounded
    /// UP to a whole tick, since a fraction of a tick is not something the
    /// program can observe.
    pub fn advance(&mut self, seconds: f64) -> Result<(), PlcTestError> {
        let interval_s = self.interval_us()? as f64 / 1_000_000.0;
        // -(-seconds // interval_s), with Python's float floor division:
        // 0.25 s of 10 ms ticks is 25, where 0.25 / 0.01 rounds to 25.0 but
        // the exact quotient is just under it.
        let ticks = -python_floor_div(-seconds, interval_s);
        self.tick((ticks as i64).max(1))
    }

    // -- introspection -----------------------------------------------------

    /// STOP, RUN or FAULT, as the runtime itself reports it.
    pub fn state(&mut self) -> Result<String, PlcTestError> {
        let status = self.call("status", json!({}))?;
        Ok(status
            .get("state")
            .map_or_else(|| "?".to_owned(), python_str))
    }

    /// Scans run, from the shared memory.
    pub fn scan_count(&mut self) -> Result<u32, PlcTestError> {
        Ok(self.regions()?.scan_count)
    }

    /// The device log (scan-engine-protocol.md) - where the trap text of a
    /// FAULT and any driver complaints land.
    pub fn log(&mut self, since: u64) -> Result<Vec<Value>, PlcTestError> {
        let answer = self.call("log", json!({"since": since}))?;
        Ok(answer
            .get("entries")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default())
    }

    /// What the module wrote into its log ring about this failure - a
    /// Python traceback, say. The module clears the ring first
    /// (wasmplc-core/spec/abi.md §2), so what is there is exactly this
    /// fault's report.
    fn python_fault(&mut self) -> Result<String, PlcTestError> {
        let lines: Vec<String> = self
            .log(0)?
            .iter()
            .filter(|e| e.get("source").and_then(Value::as_str) == Some("program"))
            .map(|e| text_of(e, "text").to_owned())
            .collect();
        Ok(if lines.is_empty() {
            "(the program wrote nothing into the device log)".to_owned()
        } else {
            lines.join("\n")
        })
    }

    fn last_trap(&mut self) -> Result<String, PlcTestError> {
        let mut trap = "no trap message in the device log".to_owned();
        for entry in self.log(0)?.iter().rev() {
            if text_of(entry, "severity") == "E" && text_of(entry, "source") == "runtime" {
                trap = text_of(entry, "text").to_owned();
                break;
            }
        }
        // A module that says why it stopped (its log ring,
        // wasmplc-core/spec/abi.md §2 - "division by zero in MAIN, line 7")
        // says more than the trap.
        let status = self.call("status", json!({}))?;
        let reason = status
            .get("fault_reason")
            .filter(|r| counts_as_true(r))
            .map(python_str);
        Ok(match reason {
            Some(reason) if !trap.contains(&reason) => format!("{reason} ({trap})"),
            _ => trap,
        })
    }
}

impl Drop for PlcProgram {
    fn drop(&mut self) {
        self.close();
    }
}

/// The checkout's scan engine: wasmplc-runtime-linux/scan_engine beside
/// the repository the toolchain is in.
fn default_scan_engine() -> PathBuf {
    let toolchain = crate::build::toolchain_dir();
    let repos = toolchain
        .parent()
        .and_then(Path::parent)
        .map_or_else(|| PathBuf::from("/"), Path::to_path_buf);
    repos.join("wasmplc-runtime-linux").join("scan_engine")
}

fn file_stem(path: &Path) -> String {
    path.file_stem()
        .map_or_else(String::new, |s| s.to_string_lossy().into_owned())
}

fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || {
            absolute(path)
                .file_name()
                .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
        },
        |n| n.to_string_lossy().into_owned(),
    )
}

fn write_file(path: &Path, text: &str) -> Result<(), PlcTestError> {
    std::fs::write(path, text)
        .map_err(|why| PlcTestError::new(format!("{}: {why}", path.display())))
}

/// Python's truth of a JSON value.
fn counts_as_true(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(items) => !items.is_empty(),
    }
}

/// `str()` of a JSON value: a string as it is, the rest as Python writes
/// it.
fn python_str(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        other => python_repr(other),
    }
}

fn as_f64(value: &Value) -> f64 {
    value.as_f64().unwrap_or(0.0)
}

/// `f"{x:.{digits}f}"`.
fn fixed(x: f64, digits: usize) -> String {
    format!("{x:.digits$}")
}

/// `f"{x:.0%}"`.
fn percent(x: f64) -> String {
    format!("{:.0}%", x * 100.0)
}

/// Python's `a // b` of two floats (floatobject.c `float_floor_div`): the
/// floor of the exact quotient, which `(a / b).floor()` is not where the
/// division rounds up to a whole number.
fn python_floor_div(a: f64, b: f64) -> f64 {
    let modulo = a % b;
    let mut quotient = (a - modulo) / b;
    if modulo != 0.0 && ((b < 0.0) != (modulo < 0.0)) {
        quotient -= 1.0;
    }
    if quotient != 0.0 {
        let mut floored = quotient.floor();
        if quotient - floored > 0.5 {
            floored += 1.0;
        }
        floored
    } else {
        (0.0f64).copysign(a / b)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kept_build_unused_for_a_week_is_removed_and_a_used_one_stays() {
        let root = tempfile::tempdir().unwrap();
        let week_and_a_day_ago =
            std::time::SystemTime::now() - KEPT_UNUSED_FOR - Duration::from_secs(24 * 3600);
        let entry_of = |name: &str, used: std::time::SystemTime| {
            let entry = root.path().join(name);
            std::fs::create_dir(&entry).unwrap();
            let module = std::fs::File::create(entry.join("x.wasm")).unwrap();
            module.set_modified(used).unwrap();
            std::fs::File::open(&entry)
                .unwrap()
                .set_modified(used)
                .unwrap();
            entry
        };
        let unused = entry_of("unused", week_and_a_day_ago);
        let used = entry_of("used", std::time::SystemTime::now());
        // Made long ago, but its module was used just now (kept_build).
        let used_again = entry_of("used-again", week_and_a_day_ago);
        assert!(kept_build(&used_again.join("x.wasm")).is_some());
        remove_unused_entries(root.path());
        assert!(!unused.exists());
        assert!(used.exists());
        assert!(used_again.exists());
    }

    #[test]
    fn floor_division_is_pythons() {
        assert_eq!(-python_floor_div(-0.25, 0.01), 25.0);
        assert_eq!(-python_floor_div(-0.001, 0.01), 1.0);
        assert_eq!(-python_floor_div(-30.0, 0.01), 3000.0);
        assert_eq!(-python_floor_div(-2.1, 1.0), 3.0);
        assert_eq!(python_floor_div(7.0, 2.0), 3.0);
    }

    #[test]
    fn times_read_as_pythons_types_write_them() {
        let one_and_a_half = decode_time("TIME", 1_520_000_000, "T").unwrap();
        assert_eq!(one_and_a_half, PlcValue::time_ms(1520));
        assert_eq!(one_and_a_half.python_str(), "0:00:01.520000");
        assert_eq!(
            decode_time("TIME", -1000, "T").unwrap().python_str(),
            "-1 day, 23:59:59.999999"
        );
        assert_eq!(
            decode_time("DATE", 946_684_800 * 1_000_000_000, "D")
                .unwrap()
                .python_str(),
            "2000-01-01"
        );
        assert_eq!(
            decode_time("DT", 1_791_124_217 * 1_000_000_000, "D")
                .unwrap()
                .python_str(),
            "2026-10-04 14:30:17"
        );
        assert!(decode_time("TOD", -1, "X").is_err());
        assert_eq!(
            PlcValue::time_ms(5000).python_repr(),
            "datetime.timedelta(seconds=5)"
        );
    }

    #[test]
    fn writes_pack_as_struct_pack() {
        let int = json!({"path": "X", "type": "INT", "offset": 0});
        assert_eq!(encode(&int, &PlcValue::Int(-2)).unwrap(), vec![0xfe, 0xff]);
        assert_eq!(
            encode(&int, &PlcValue::Real(1.0)).unwrap_err().to_string(),
            "X: 1.0 does not fit a INT"
        );
        assert!(encode(&int, &PlcValue::Int(40000)).is_err());
        let real = json!({"path": "R", "type": "REAL", "offset": 0});
        assert_eq!(
            encode(&real, &PlcValue::Int(60)).unwrap(),
            60f32.to_le_bytes()
        );
        let time = json!({"path": "T", "type": "TIME", "offset": 0});
        assert_eq!(
            encode(&time, &PlcValue::Int(1)).unwrap_err().to_string(),
            "T: writing a TIME is not supported yet - only BOOL and numbers"
        );
    }
}
