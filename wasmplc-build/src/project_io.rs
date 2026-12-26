//! project_io - bridges a project's `io_map.json` device/bus/channel
//! mapping (ARCHITECTURE.md §7) to the `wasmplc.io` custom section
//! (wasmplc-core/spec/abi.md §5b), generating the ST declarations along the
//! way. Ported from ../project_io.py, function for function.
//!
//! `io_map.json` is the single source of truth for I/O topology: a
//! structured, GUI-managed project file (the Workbench's device tree edits
//! it; spec shape below). At build time this module:
//!
//! 1. parses + validates it ([`parse_io_map`]),
//! 2. generates a `VAR_GLOBAL ... END_VAR` block of `AT`-located BOOL
//!    declarations and splices it into the project's `CONFIGURATION`
//!    ([`splice_global_block`]) - so the ST the user maintains never
//!    contains generated declarations, and the two representations can't
//!    drift because one is derived from the other on every build,
//! 3. cross-references the compiled offsets and emits the `wasmplc.io`
//!    entries ([`generate_io_manifest`]), same fatal-on-mismatch posture as
//!    matiec_retain/matiec_aux.
//!
//! Each channel compiles to a located `VAR_GLOBAL` named by its `label` (a
//! symbolic tag, e.g. `START_BUTTON`). A GPIO's label is required; an I/O
//! module's pin without one is the generated `{owner}_{channel}` name
//! (`pcf8574_20_pin3`) - see [`generate_global_block`] and
//! spec/io-tags.md. User programs reference that name and DON'T write the
//! `VAR_EXTERNAL` themselves: [`splice_external_blocks`] injects the
//! matching block per POU into the build's temp source (same "generated
//! declarations never touch project text" rule as the `VAR_GLOBAL` splice).
//!
//! Schema (version 0):
//!
//! ```text
//! {
//!   "version": 0,
//!   "buses":    [{"name", "kind": "gpio"|"i2c"|"can", "params": {...}}],
//!   "io_modules": [{"name", "bus", "descriptor": "id",
//!                 "driver", "params": {...}, "refresh_hz": int,
//!                 "clear_invalid_inputs"?: bool, "fault_on_loss"?: bool}],
//!   "channels": [{"owner", "channel", "direction": "input"|"output",
//!                 "at": "%IX..."|"%QX...", "label"?: "SYMBOLIC_TAG",  # required on a gpio bus
//!                 "kind"?: "digital"|"pwm"|"analog"|"rgb"|"health", "freq_hz"?: int,
//!                 "on_stop"?: "off"|"hold",
//!                 "pwm_device"?: str, "pwm_channel"?: int}]
//! }
//! ```
//!
//! `owner` is an I/O module name for i2c/can channels, or a bus name
//! directly for gpio channels (no chip to describe, so no device layer). A
//! channel's trailing digits are its physical bit/line index (`pin3` -> 3,
//! gpio channel "5" -> 5) - a device's inputs and outputs commonly share
//! one physical word at different bit positions, so the process-image
//! offset alone can't tell a driver which physical bit a channel is.
//!
//! Channels are BOOL-backed digital channels (`%IX`/`%QX` locations) -
//! PCF8574 pins, raspihats digital channels, GPIO lines - with other kinds:
//!
//! - a **PWM output** (`"kind": "pwm"`, spec/pwm.md), a gpio-bus output at
//!   a `%QW` word the program writes as an INT duty, 0..10000 in hundredths
//!   of a percent, at a frequency fixed here (`freq_hz`). It carries no bit
//!   run: the manifest lists it under the gpio entry's `pwm` key, one item
//!   per line, at the word's own offset. `pwm_device`/`pwm_channel` name
//!   the Linux PWM controller (its sysfs device name, e.g. `fe20c000.pwm`)
//!   and channel behind the line - copied by the Workbench from the
//!   platform descriptor, since the toolchain never reads the catalog; a
//!   runtime that picks its own PWM channels (the ESP32's LEDC) ignores
//!   them. `on_stop` is what the output does in STOP: `off` (the default -
//!   a waveform left running with no program watching it is a machine
//!   still powered) or `hold`, the duty the program last wrote. A FAULT
//!   turns it off either way (spec/pwm.md §7).
//! - an **analog input** (`"kind": "analog"`, spec/analog.md): a gpio-bus
//!   input at a `%IW` word the runtime writes as an INT in **millivolts**,
//!   listed under the gpio entry's `analog` key like `pwm`. Inputs only,
//!   for now - analog outputs wait for a DAC board.
//! - a module's **health** (`"kind": "health"`, wasmplc/spec/io-loss.md):
//!   its `comm_ok`, an input channel named `comm_ok` at a `%IX` bit the
//!   Workbench allocates for every I/O module, which the RUNTIME writes - 1
//!   while the module answers, 0 once it is lost. Emitted as the entry's
//!   `health` run, beside two settings of the module itself:
//!   `clear_invalid_inputs` (a lost module's inputs read 0) and
//!   `fault_on_loss` (a lost module faults the program).
//! - an **RGB LED** (`"kind": "rgb"`, wasmplc/spec/rgb.md): one addressable
//!   WS2812/SK6812-type pixel on a gpio-bus output, at a `%QD` double word
//!   the program writes as a DWORD colour, `16#RRGGBB` (the top byte is not
//!   read). Listed under the gpio entry's `rgb` key like `pwm`.
//!
//! Contiguity is by construction here, then verified against the compiled
//! layout anyway: the generated block emits each (owner, direction)
//! group's channels consecutively, and the compiler lays located globals
//! out in declaration order, so each group's compiled offsets form one
//! unbroken run - which is what lets the scan engine do one bulk memcpy
//! per device per poll. The verification stays because "by construction"
//! claims about a compiler's layout are exactly the kind this toolchain
//! has learned not to trust unchecked.
//!
//! # The parsed map
//!
//! [`parse_io_map`] returns the Python's dict as a JSON value, keys in the
//! Python's order, so what is written of it is the same and other modules
//! (wasmplc_capabilities::project_needs) read it as they read the Python's:
//! `{"buses": {name: {kind, params}}, "io_modules": {name: {bus,
//! descriptor, driver, params, refresh_hz, clear_invalid_inputs,
//! fault_on_loss}}, "channels": [{owner, channel, direction, at,
//! field_name, label, symbol_name, kind, pwm}]}`.
//!
//! # Public API
//!
//! - `pub use SpecError` (modkit's gen_layout::SpecError, as the Python
//!   imported it from gen_layout).
//! - `pub const PWM_DUTY_FULL: i64 = 10000`
//! - `pub const EXTERNAL_MARKER: &str`
//! - `pub static IDENT_RE`, `pub static CONFIGURATION_RE: LazyLock<Regex>`
//! - `pub fn mask_st(text: &str) -> String`
//! - `pub fn python_json_loads(text: &str) -> Result<Value, JsonDecodeError>`
//!   (`json.loads`, with its error messages; see its doc)
//! - `pub fn parse_io_map(text: &str) -> Result<Value, SpecError>`
//! - `pub fn generate_global_block(io_map: &Value) -> String`
//! - `pub fn splice_global_block(source_text: &str, io_map: &Value) -> Result<String, SpecError>`
//! - `pub struct Global` (a global splice_external_blocks takes) and
//!   `Global::as_dict(&self) -> Value` (the Python's dict for it)
//! - `pub fn io_globals(io_map: &Value) -> Vec<Global>`
//! - `pub fn splice_external_blocks(source_text: &str, globals: &[Global]) -> Result<String, SpecError>`
//! - `pub fn generate_monitor_manifest(io_map: &Value) -> Vec<Value>`
//! - `pub fn generate_io_manifest(io_map: &Value, pi_symbols: &[Field]) -> Result<Vec<Value>, SpecError>`
//! - `pub fn output_safe_state_warnings(io_map: &Value) -> Vec<String>`

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt;
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Number, Value};
use wasmplc_modkit::gen_layout::Field;
use wasmplc_modkit::python_text::{python_repr, str_repr};

use crate::wasmplc_capabilities::{counts_as_true, python_int_of_text};

pub use wasmplc_modkit::gen_layout::SpecError;

// Python's `$` (without MULTILINE) also matches before a final `\n`, so
// each `re.match(r"^...$")` here allows one: `\n?$`. Python's `\d` takes
// any Unicode decimal digit and `int()` reads them; here a digit is ASCII,
// which is all a location or a channel name is ever written with.
static NAME_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\w+\n?$").expect("NAME_RE"));
// Exactly byte.bit since wasmplc-1 (wasmplc-core/spec/abi.md §2a): the two
// components ARE the packed-image position, so hierarchical (%IX1.2.3) and
// bare-bit (%IX5) forms have no defined meaning here.
static BOOL_LOCATION_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^%[IQ]X[0-9]+\.[0-9]+\n?$").expect("BOOL_LOCATION_RE"));
static PWM_LOCATION_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^%QW([0-9]+)\n?$").expect("PWM_LOCATION_RE"));
static ANALOG_LOCATION_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^%IW([0-9]+)\n?$").expect("ANALOG_LOCATION_RE"));
static RGB_LOCATION_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^%QD([0-9]+)\n?$").expect("RGB_LOCATION_RE"));
static PWM_DEVICE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[\w.:-]+\n?$").expect("PWM_DEVICE_RE"));
/// The duty scale a PWM channel's INT runs on (spec/pwm.md §5): hundredths
/// of a percent. The runtimes clamp to it; the constant is here so the
/// number lives next to the schema that promises it.
pub const PWM_DUTY_FULL: i64 = 10000;
// A sanity bound only; what a chip can actually make is the platform
// descriptor's to say, and the platform check's to refuse.
const PWM_MAX_FREQ_HZ: i64 = 40_000_000;
static TRAILING_DIGITS_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"([0-9]+)\n?$").expect("TRAILING_DIGITS_RE"));

/// A user-facing channel label *replaces* the generated `{owner}_{channel}`
/// name as the located global - and a GPIO has no generated name, only its
/// label: matiec forbids two located globals at one address, so a symbolic
/// tag is a rename, not a second global - the vendor model (one tag per
/// point, the address/identity kept in the mapping table). A label must
/// therefore be a valid IEC identifier: letter/underscore first, no leading
/// digit.
///
/// `IDENT_RE.is_match(s)` is Python's `_IDENT_RE.match(s)`: its `$` also
/// matches before a final `\n`, so the pattern allows one (the match text
/// then includes it; only test with it).
pub static IDENT_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z_]\w*\n?$").expect("IDENT_RE"));

/// A `CONFIGURATION <name>` line (multi-line mode); group 1 is the line
/// without its newline.
pub static CONFIGURATION_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?m)^([ \t]*CONFIGURATION[ \t]+\w+[ \t]*)$").expect("CONFIGURATION_RE")
});

const BUS_KINDS: [&str; 4] = ["gpio", "i2c", "can", "canopen"];

/// How many bytes of the process image a non-digital channel's value takes.
fn value_bytes(kind: &str) -> u128 {
    match kind {
        "rgb" => 4,
        _ => 2, // pwm, analog
    }
}

// ---- Python's text and values ---------------------------------------------

/// What Python's `str.isspace` takes for space: Unicode's, and the four
/// ASCII separators (file, group, record, unit) with it.
pub(crate) fn is_python_space(c: char) -> bool {
    c.is_whitespace() || matches!(c, '\x1c'..='\x1f')
}

/// `s.strip()`.
pub(crate) fn python_strip(s: &str) -> &str {
    s.trim_matches(is_python_space)
}

/// `s.split()`: on runs of whitespace, no empty pieces.
pub(crate) fn python_split(s: &str) -> Vec<&str> {
    s.split(is_python_space).filter(|p| !p.is_empty()).collect()
}

/// `int(s)` of a run of ASCII digits (perhaps with the `\n` a Python `$`
/// let through). Saturates where Python's int would just grow: no
/// location is written with 39 digits.
fn digits_value(s: &str) -> u128 {
    let digits = s.trim_end_matches('\n');
    digits.parse::<u128>().unwrap_or(u128::MAX / 2)
}

/// `isinstance(v, int)`: a JSON integer, or a bool (Python's bool is an int).
fn is_python_int(v: &Value) -> bool {
    v.is_i64() || v.is_u64() || v.is_boolean()
}

/// `isinstance(v, int) and not isinstance(v, bool)`.
fn is_int_not_bool(v: &Value) -> bool {
    v.is_i64() || v.is_u64()
}

/// The integer a Python int (bool included) is, wide enough for any JSON
/// integer.
fn int_value(v: &Value) -> i128 {
    match v {
        Value::Bool(b) => i128::from(*b),
        Value::Number(n) => n
            .as_i64()
            .map(i128::from)
            .or_else(|| n.as_u64().map(i128::from))
            .unwrap_or(0),
        _ => 0,
    }
}

/// `repr()` of what `dict.get` gave: None when absent.
fn repr_of(v: Option<&Value>) -> String {
    python_repr(v.unwrap_or(&Value::Null))
}

/// `v == "text"` in Python, for a JSON value.
fn is_str(v: Option<&Value>, text: &str) -> bool {
    v.and_then(Value::as_str) == Some(text)
}

/// A field of a JSON object that is known to be a string (parse_io_map
/// validated it).
fn str_field<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

/// Iterating a JSON value the way Python's `for x in value` does: a list's
/// items; a dict's keys and a str's characters (each a str); nothing for
/// an empty one. A number, bool or None is a TypeError in Python (a
/// traceback, not a message); here it iterates as one non-object item, so
/// the caller's "must be an object" refusal names it.
fn python_iter(v: &Value) -> Vec<Value> {
    match v {
        Value::Array(items) => items.clone(),
        Value::Object(map) => map.keys().map(|k| Value::String(k.clone())).collect(),
        Value::String(s) => s.chars().map(|c| Value::String(c.to_string())).collect(),
        other => vec![other.clone()],
    }
}

// ---- json.loads ------------------------------------------------------------

/// `json.JSONDecodeError`: its `str()` is `"{msg}: line {L} column {C}
/// (char {P})"`, positions in characters, as CPython's `_json` scanner
/// reports them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JsonDecodeError {
    pub msg: String,
    pub lineno: usize,
    pub colno: usize,
    pub pos: usize,
}

impl fmt::Display for JsonDecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}: line {} column {} (char {})",
            self.msg, self.lineno, self.colno, self.pos
        )
    }
}

impl std::error::Error for JsonDecodeError {}

struct JsonScanner {
    chars: Vec<char>,
}

impl JsonScanner {
    fn error(&self, msg: &str, pos: usize) -> JsonDecodeError {
        let before = &self.chars[..pos.min(self.chars.len())];
        let lineno = before.iter().filter(|&&c| c == '\n').count() + 1;
        let colno = match before.iter().rposition(|&c| c == '\n') {
            Some(newline) => pos - newline,
            None => pos + 1,
        };
        JsonDecodeError {
            msg: msg.to_owned(),
            lineno,
            colno,
            pos,
        }
    }

    fn at(&self, idx: usize) -> Option<char> {
        self.chars.get(idx).copied()
    }

    fn skip_whitespace(&self, mut idx: usize) -> usize {
        while matches!(self.at(idx), Some(' ' | '\t' | '\n' | '\r')) {
            idx += 1;
        }
        idx
    }

    fn matches_word(&self, idx: usize, word: &str) -> bool {
        word.chars()
            .enumerate()
            .all(|(k, c)| self.at(idx + k) == Some(c))
    }

    /// `scan_once`: Err(None) is its StopIteration (the caller says
    /// "Expecting value" at `idx`), Err(Some) a decode error.
    fn scan_once(&self, idx: usize) -> Result<(Value, usize), Option<JsonDecodeError>> {
        let Some(c) = self.at(idx) else {
            return Err(None);
        };
        match c {
            '"' => {
                return self
                    .scan_string(idx + 1)
                    .map(|(s, end)| (Value::String(s), end))
                    .map_err(Some)
            }
            '{' => return self.parse_object(idx + 1),
            '[' => return self.parse_array(idx + 1),
            'n' if self.matches_word(idx, "null") => return Ok((Value::Null, idx + 4)),
            't' if self.matches_word(idx, "true") => return Ok((Value::Bool(true), idx + 4)),
            'f' if self.matches_word(idx, "false") => return Ok((Value::Bool(false), idx + 5)),
            'N' if self.matches_word(idx, "NaN") => {
                return Err(Some(self.unrepresentable("NaN", idx)))
            }
            'I' if self.matches_word(idx, "Infinity") => {
                return Err(Some(self.unrepresentable("Infinity", idx)))
            }
            '-' if self.matches_word(idx, "-Infinity") => {
                return Err(Some(self.unrepresentable("-Infinity", idx)))
            }
            _ => {}
        }
        self.match_number(idx)
    }

    /// Python reads NaN and the infinities; a JSON value here cannot hold
    /// one, so they are refused - the one place this parse differs.
    fn unrepresentable(&self, what: &str, idx: usize) -> JsonDecodeError {
        self.error(&format!("{what} is not supported here"), idx)
    }

    fn match_number(&self, start: usize) -> Result<(Value, usize), Option<JsonDecodeError>> {
        let digit = |i: usize| matches!(self.at(i), Some('0'..='9'));
        let mut idx = start;
        if self.at(idx) == Some('-') {
            idx += 1;
            if idx >= self.chars.len() {
                return Err(None);
            }
        }
        match self.at(idx) {
            Some('1'..='9') => {
                idx += 1;
                while digit(idx) {
                    idx += 1;
                }
            }
            Some('0') => idx += 1,
            _ => return Err(None),
        }
        let mut is_float = false;
        if self.at(idx) == Some('.') && digit(idx + 1) {
            is_float = true;
            idx += 2;
            while digit(idx) {
                idx += 1;
            }
        }
        if matches!(self.at(idx), Some('e' | 'E')) {
            let e_start = idx;
            idx += 1;
            if matches!(self.at(idx), Some('-' | '+')) {
                idx += 1;
            }
            while digit(idx) {
                idx += 1;
            }
            if digit(idx - 1) {
                is_float = true;
            } else {
                idx = e_start;
            }
        }
        let numstr: String = self.chars[start..idx].iter().collect();
        let number = if is_float {
            let value: f64 = numstr.parse().unwrap_or(f64::INFINITY);
            match Number::from_f64(value) {
                Some(n) => n,
                None => return Err(Some(self.unrepresentable("Infinity", start))),
            }
        } else if let Ok(n) = numstr.parse::<i64>() {
            Number::from(n)
        } else if let Ok(n) = numstr.parse::<u64>() {
            Number::from(n)
        } else {
            // Past 64 bits Python keeps an exact int; a JSON value here
            // holds the nearest float.
            match numstr.parse::<f64>().ok().and_then(Number::from_f64) {
                Some(n) => n,
                None => return Err(Some(self.unrepresentable("Infinity", start))),
            }
        };
        Ok((Value::Number(number), idx))
    }

    fn scan_string(&self, mut end: usize) -> Result<(String, usize), JsonDecodeError> {
        let len = self.chars.len();
        let begin = end - 1;
        let hex = |c: char| c.to_digit(16);
        let mut out = String::new();
        loop {
            let mut c = '\0';
            let mut next = end;
            while next < len {
                c = self.chars[next];
                if c == '"' || c == '\\' {
                    break;
                } else if (c as u32) <= 0x1f {
                    return Err(self.error("Invalid control character at", next));
                }
                next += 1;
            }
            if c != '"' && c != '\\' {
                return Err(self.error("Unterminated string starting at", begin));
            }
            out.extend(&self.chars[end..next]);
            next += 1;
            if c == '"' {
                end = next;
                break;
            }
            if next == len {
                return Err(self.error("Unterminated string starting at", begin));
            }
            let escape = self.chars[next];
            let decoded: u32 = if escape != 'u' {
                end = next + 1;
                match escape {
                    '"' => '"' as u32,
                    '\\' => '\\' as u32,
                    '/' => '/' as u32,
                    'b' => 8,
                    'f' => 12,
                    'n' => 10,
                    'r' => 13,
                    't' => 9,
                    _ => return Err(self.error("Invalid \\escape", end - 2)),
                }
            } else {
                next += 1;
                end = next + 4;
                if end >= len {
                    return Err(self.error("Invalid \\uXXXX escape", next - 1));
                }
                let mut code = 0u32;
                while next < end {
                    let Some(d) = hex(self.chars[next]) else {
                        return Err(self.error("Invalid \\uXXXX escape", end - 5));
                    };
                    code = (code << 4) | d;
                    next += 1;
                }
                if (0xd800..=0xdbff).contains(&code)
                    && end + 6 < len
                    && self.chars[next] == '\\'
                    && self.chars[next + 1] == 'u'
                {
                    next += 2;
                    end += 6;
                    let mut low = 0u32;
                    while next < end {
                        let Some(d) = hex(self.chars[next]) else {
                            return Err(self.error("Invalid \\uXXXX escape", end - 5));
                        };
                        low = (low << 4) | d;
                        next += 1;
                    }
                    if (0xdc00..=0xdfff).contains(&low) {
                        code = 0x10000 + (((code - 0xd800) << 10) | (low - 0xdc00));
                    } else {
                        end -= 6;
                    }
                }
                code
            };
            // A lone surrogate Python keeps in its str; a Rust string
            // cannot hold one, so it is the replacement character.
            out.push(char::from_u32(decoded).unwrap_or('\u{fffd}'));
        }
        Ok((out, end))
    }

    fn parse_object(&self, idx: usize) -> Result<(Value, usize), Option<JsonDecodeError>> {
        let mut map = Map::new();
        let mut idx = self.skip_whitespace(idx);
        if self.at(idx) != Some('}') {
            loop {
                if self.at(idx) != Some('"') {
                    return Err(Some(
                        self.error("Expecting property name enclosed in double quotes", idx),
                    ));
                }
                let (key, next) = self.scan_string(idx + 1).map_err(Some)?;
                idx = self.skip_whitespace(next);
                if self.at(idx) != Some(':') {
                    return Err(Some(self.error("Expecting ':' delimiter", idx)));
                }
                idx = self.skip_whitespace(idx + 1);
                let (value, next) = self.scan_value(idx)?;
                // A repeated key keeps its first place and takes the last
                // value, as a Python dict does.
                map.insert(key, value);
                idx = self.skip_whitespace(next);
                if self.at(idx) == Some('}') {
                    break;
                }
                if self.at(idx) != Some(',') {
                    return Err(Some(self.error("Expecting ',' delimiter", idx)));
                }
                idx = self.skip_whitespace(idx + 1);
            }
        }
        Ok((Value::Object(map), idx + 1))
    }

    fn parse_array(&self, idx: usize) -> Result<(Value, usize), Option<JsonDecodeError>> {
        let mut items = Vec::new();
        let mut idx = self.skip_whitespace(idx);
        if self.at(idx) != Some(']') {
            loop {
                let (value, next) = self.scan_value(idx)?;
                items.push(value);
                idx = self.skip_whitespace(next);
                if self.at(idx) == Some(']') {
                    break;
                }
                if self.at(idx) != Some(',') {
                    return Err(Some(self.error("Expecting ',' delimiter", idx)));
                }
                idx = self.skip_whitespace(idx + 1);
            }
        }
        Ok((Value::Array(items), idx + 1))
    }

    /// A value inside an object or array: CPython's StopIteration there
    /// becomes "Expecting value" at the value's place.
    fn scan_value(&self, idx: usize) -> Result<(Value, usize), Option<JsonDecodeError>> {
        self.scan_once(idx)
            .map_err(|e| Some(e.unwrap_or_else(|| self.error("Expecting value", idx))))
    }
}

/// `json.loads(text)`, with the messages and positions of its
/// `JSONDecodeError`. Objects keep their keys in the text's order; a
/// repeated key keeps its first place and its last value.
///
/// Where it cannot be Python's: NaN, Infinity and -Infinity (and a float
/// too large for f64) are refused, since a JSON value holds none; an
/// integer past 64 bits becomes the nearest float; a lone surrogate
/// `\uD800` becomes U+FFFD.
pub fn python_json_loads(text: &str) -> Result<Value, JsonDecodeError> {
    let scanner = JsonScanner {
        chars: text.chars().collect(),
    };
    if text.starts_with('\u{feff}') {
        return Err(scanner.error("Unexpected UTF-8 BOM (decode using utf-8-sig)", 0));
    }
    let start = scanner.skip_whitespace(0);
    let (value, end) = scanner
        .scan_once(start)
        .map_err(|e| e.unwrap_or_else(|| scanner.error("Expecting value", start)))?;
    let end = scanner.skip_whitespace(end);
    if end != scanner.chars.len() {
        return Err(scanner.error("Extra data", end));
    }
    Ok(value)
}

// ---- parse_io_map ----------------------------------------------------------

fn channel_index(channel_name: &str) -> Result<u128, SpecError> {
    match TRAILING_DIGITS_RE.captures(channel_name) {
        Some(m) => Ok(digits_value(&m[1])),
        None => Err(SpecError::new(format!(
            "io_map.json: channel {} has no trailing digit to use as a bit/line index",
            str_repr(channel_name)
        ))),
    }
}

fn require(cond: bool, msg: impl FnOnce() -> String) -> Result<(), SpecError> {
    if cond {
        Ok(())
    } else {
        Err(SpecError::new(format!("io_map.json: {}", msg())))
    }
}

/// Parses + validates io_map.json. Returns `{"buses": {name: {...}},
/// "io_modules": {name: {...}}, "channels": [{...}]}` (module docs). Fatal
/// (SpecError) on anything malformed: this file is machine-written, so a
/// broken one is a bug upstream, not a mid-edit state to tolerate (the
/// Workbench's own tolerant reader is separate,
/// workbench/src/lib/project/io-map-parse.ts).
pub fn parse_io_map(text: &str) -> Result<Value, SpecError> {
    let raw = python_json_loads(text)
        .map_err(|exc| SpecError::new(format!("io_map.json: not valid JSON: {exc}")))?;
    require(raw.is_object(), || "top level must be an object".into())?;
    let version = raw.get("version");
    // `== 0` in Python: also 0.0 and False.
    let version_is_zero = match version {
        Some(Value::Number(n)) => n.as_f64() == Some(0.0),
        Some(Value::Bool(b)) => !b,
        _ => false,
    };
    require(version_is_zero, || {
        format!("unsupported version {} (expected 0)", repr_of(version))
    })?;

    let empty = Value::Array(Vec::new());
    let mut buses = Map::new();
    for b in python_iter(raw.get("buses").unwrap_or(&empty)) {
        require(b.is_object(), || "each bus must be an object".into())?;
        let name = b.get("name");
        let kind = b.get("kind");
        let name_text = name.and_then(Value::as_str).unwrap_or("");
        require(
            name.is_some_and(Value::is_string) && NAME_RE.is_match(name_text),
            || format!("bad bus name {}", repr_of(name)),
        )?;
        require(
            kind.and_then(Value::as_str)
                .is_some_and(|k| BUS_KINDS.contains(&k)),
            || {
                format!(
                    "bus {}: unknown kind {}",
                    str_repr(name_text),
                    repr_of(kind)
                )
            },
        )?;
        require(!buses.contains_key(name_text), || {
            format!("bus {} declared more than once", str_repr(name_text))
        })?;
        let empty_params = Value::Object(Map::new());
        let params = b.get("params").unwrap_or(&empty_params);
        require(params.is_object(), || {
            format!("bus {}: params must be an object", str_repr(name_text))
        })?;
        let mut bus = Map::new();
        bus.insert("kind".into(), kind.cloned().unwrap_or(Value::Null));
        bus.insert("params".into(), params.clone());
        buses.insert(name_text.to_owned(), Value::Object(bus));
    }

    let mut devices = Map::new();
    // `devices` is the pre-rename alias, accepted on read exactly as
    // `protocol` still is for `driver` (wasmplc-core/spec/abi.md §5b).
    let raw_modules = match raw.get("io_modules") {
        Some(modules) if !modules.is_null() => modules,
        _ => raw.get("devices").unwrap_or(&empty),
    };
    for d in python_iter(raw_modules) {
        require(d.is_object(), || "each I/O module must be an object".into())?;
        let name = d.get("name");
        let name_text = name.and_then(Value::as_str).unwrap_or("");
        let quoted = str_repr(name_text);
        require(
            name.is_some_and(Value::is_string) && NAME_RE.is_match(name_text),
            || format!("bad I/O module name {}", repr_of(name)),
        )?;
        require(!devices.contains_key(name_text), || {
            format!("I/O module {quoted} declared more than once")
        })?;
        require(!buses.contains_key(name_text), || {
            format!("I/O module {quoted} collides with a bus name")
        })?;
        let bus = d.get("bus");
        let bus_name = bus.and_then(Value::as_str);
        let declared_bus = bus_name.and_then(|b| buses.get(b));
        require(declared_bus.is_some(), || {
            format!(
                "I/O module {quoted} references undeclared bus {}",
                repr_of(bus)
            )
        })?;
        require(
            !is_str(declared_bus.and_then(|b| b.get("kind")), "gpio"),
            || format!("I/O module {quoted}: gpio buses take channels directly, not modules"),
        )?;
        let descriptor = d.get("descriptor");
        // `driver` names the scan engine driver (spec/drivers.md §1);
        // `protocol` is accepted as the pre-rename alias so old io_map.json
        // files load.
        let driver = d.get("driver").or_else(|| d.get("protocol"));
        // Descriptors are unversioned (2026-08-11); a legacy `id@version`
        // pin from an older io_map.json is accepted and stripped to the id.
        let descriptor_id = descriptor
            .and_then(Value::as_str)
            .map(|s| s.split('@').next().unwrap_or(""));
        require(descriptor_id.is_some_and(|id| !id.is_empty()), || {
            format!(
                "I/O module {quoted}: descriptor must name a catalog id, got {}",
                repr_of(descriptor)
            )
        })?;
        require(
            driver
                .and_then(Value::as_str)
                .is_some_and(|s| !s.is_empty()),
            || format!("I/O module {quoted}: missing driver"),
        )?;
        let refresh_hz = d.get("refresh_hz");
        require(
            refresh_hz.is_some_and(|r| is_python_int(r) && int_value(r) > 0),
            || {
                format!(
                    "I/O module {quoted}: refresh_hz must be a positive integer, got {}",
                    repr_of(refresh_hz)
                )
            },
        )?;
        let empty_params = Value::Object(Map::new());
        let params = d.get("params").unwrap_or(&empty_params);
        require(params.is_object(), || {
            format!("I/O module {quoted}: params must be an object")
        })?;
        let mut device = Map::new();
        device.insert("bus".into(), bus.cloned().unwrap_or(Value::Null));
        device.insert(
            "descriptor".into(),
            Value::from(descriptor_id.unwrap_or("")),
        );
        device.insert("driver".into(), driver.cloned().unwrap_or(Value::Null));
        device.insert("params".into(), params.clone());
        device.insert(
            "refresh_hz".into(),
            refresh_hz.cloned().unwrap_or(Value::Null),
        );
        // WHEN IT STOPS ANSWERING (wasmplc/spec/io-loss.md, florin
        // 2026-12-14): absent is false - a map written before these holds
        // its inputs and never faults, as it always did.
        for flag in ["clear_invalid_inputs", "fault_on_loss"] {
            let value = d.get(flag).cloned().unwrap_or(Value::Bool(false));
            require(value.is_boolean(), || {
                format!(
                    "I/O module {quoted}: {flag} must be true or false, got {}",
                    python_repr(&value)
                )
            })?;
            device.insert(flag.into(), value);
        }
        devices.insert(name_text.to_owned(), Value::Object(device));
    }

    let mut channels: Vec<Value> = Vec::new();
    let mut seen_channels: HashSet<(String, String, String)> = HashSet::new();
    let mut seen_locations: HashSet<String> = HashSet::new();
    for c in python_iter(raw.get("channels").unwrap_or(&empty)) {
        require(c.is_object(), || "each channel must be an object".into())?;
        let owner_value = c.get("owner");
        let channel_value = c.get("channel");
        let owner = owner_value.and_then(Value::as_str).unwrap_or("");
        let channel = channel_value.and_then(Value::as_str).unwrap_or("");
        require(
            owner_value.is_some_and(Value::is_string)
                && channel_value.is_some_and(Value::is_string)
                && NAME_RE.is_match(channel),
            || {
                format!(
                    "bad channel {}.{}",
                    repr_of(owner_value),
                    repr_of(channel_value)
                )
            },
        )?;
        let on_bus = buses.get(owner);
        if let Some(bus) = on_bus {
            let bus_kind = str_field(bus, "kind");
            require(bus_kind == "gpio", || {
                format!(
                    "channel {owner}.{channel}: owner is a {bus_kind} bus - \
                     only gpio channels may attach directly to a bus"
                )
            })?;
        } else {
            require(devices.contains_key(owner), || {
                format!(
                    "channel owner {} is neither a declared I/O module nor a gpio bus",
                    str_repr(owner)
                )
            })?;
        }
        let owner_is_module = devices.contains_key(owner);
        let direction_value = c.get("direction");
        let direction = direction_value.and_then(Value::as_str).unwrap_or("");
        require(
            is_str(direction_value, "input") || is_str(direction_value, "output"),
            || {
                format!(
                    "channel {owner}.{channel}: direction must be 'input' or 'output', got {}",
                    repr_of(direction_value)
                )
            },
        )?;
        let default_kind = Value::from("digital");
        let kind_value = c.get("kind").unwrap_or(&default_kind);
        let ch_kind = kind_value.as_str().unwrap_or("");
        require(
            kind_value.is_string()
                && ["digital", "pwm", "analog", "rgb", "health"].contains(&ch_kind),
            || {
                format!(
                    "channel {owner}.{channel}: kind must be 'digital', 'pwm', 'analog', 'rgb' or \
                     'health', got {}",
                    python_repr(kind_value)
                )
            },
        )?;
        let at_value = c.get("at");
        let at = at_value.and_then(Value::as_str).unwrap_or("");
        let at_is_str = at_value.is_some_and(Value::is_string);
        let mut pwm = Value::Null;
        match ch_kind {
            "health" => {
                require(owner_is_module, || {
                    format!("channel {owner}.{channel}: a health channel belongs to an I/O module")
                })?;
                require(channel == "comm_ok", || {
                    format!("channel {owner}.{channel}: a module's health channel is named comm_ok")
                })?;
                require(direction == "input", || {
                    format!("channel {owner}.{channel}: comm_ok is an input")
                })?;
                require(
                    at_is_str && BOOL_LOCATION_RE.is_match(at) && at.starts_with("%IX"),
                    || {
                        format!(
                            "channel {owner}.{channel}: comm_ok's 'at' must be a %IX bit, got {}",
                            repr_of(at_value)
                        )
                    },
                )?;
            }
            "analog" => {
                require(on_bus.is_some(), || {
                    format!(
                        "channel {owner}.{channel}: an analog channel belongs to a gpio bus, not an I/O module"
                    )
                })?;
                require(direction == "input", || {
                    format!(
                        "channel {owner}.{channel}: analog outputs are not supported yet (spec/analog.md §5)"
                    )
                })?;
                require(at_is_str && ANALOG_LOCATION_RE.is_match(at), || {
                    format!(
                        "channel {owner}.{channel}: an analog channel's 'at' must be a %IW word, got {}",
                        repr_of(at_value)
                    )
                })?;
            }
            "rgb" => {
                require(on_bus.is_some(), || {
                    format!(
                        "channel {owner}.{channel}: an RGB LED belongs to a gpio bus, not an I/O module"
                    )
                })?;
                require(direction == "output", || {
                    format!("channel {owner}.{channel}: an RGB LED is an output")
                })?;
                require(at_is_str && RGB_LOCATION_RE.is_match(at), || {
                    format!(
                        "channel {owner}.{channel}: an RGB LED's 'at' must be a %QD double word, got {}",
                        repr_of(at_value)
                    )
                })?;
            }
            "pwm" => {
                require(on_bus.is_some(), || {
                    format!(
                        "channel {owner}.{channel}: a PWM channel belongs to a gpio bus, not an I/O module"
                    )
                })?;
                require(direction == "output", || {
                    format!("channel {owner}.{channel}: a PWM channel is an output")
                })?;
                require(at_is_str && PWM_LOCATION_RE.is_match(at), || {
                    format!(
                        "channel {owner}.{channel}: a PWM channel's 'at' must be a %QW word, got {}",
                        repr_of(at_value)
                    )
                })?;
                let freq = c.get("freq_hz");
                require(
                    freq.is_some_and(|f| {
                        is_int_not_bool(f)
                            && 0 < int_value(f)
                            && int_value(f) <= i128::from(PWM_MAX_FREQ_HZ)
                    }),
                    || {
                        format!(
                            "channel {owner}.{channel}: freq_hz must be an integer from 1 to {PWM_MAX_FREQ_HZ}, got {}",
                            repr_of(freq)
                        )
                    },
                )?;
                let mut settings = Map::new();
                settings.insert("freq_hz".into(), freq.cloned().unwrap_or(Value::Null));
                let default_on_stop = Value::from("off");
                let on_stop = c.get("on_stop").unwrap_or(&default_on_stop);
                require(
                    is_str(Some(on_stop), "off") || is_str(Some(on_stop), "hold"),
                    || {
                        format!(
                            "channel {owner}.{channel}: on_stop must be 'off' or 'hold', got {}",
                            python_repr(on_stop)
                        )
                    },
                )?;
                if is_str(Some(on_stop), "hold") {
                    settings.insert("on_stop".into(), Value::from("hold")); // absent in the manifest means off
                }
                let device = c.get("pwm_device").filter(|d| !d.is_null());
                if let Some(device) = device {
                    require(
                        device.as_str().is_some_and(|d| PWM_DEVICE_RE.is_match(d)),
                        || {
                            format!(
                                "channel {owner}.{channel}: pwm_device must be a sysfs device name, got {}",
                                python_repr(device)
                            )
                        },
                    )?;
                    let pwm_channel = c.get("pwm_channel");
                    require(
                        pwm_channel.is_some_and(|p| is_int_not_bool(p) && int_value(p) >= 0),
                        || {
                            format!(
                                "channel {owner}.{channel}: pwm_device needs a pwm_channel (0 or more), got {}",
                                repr_of(pwm_channel)
                            )
                        },
                    )?;
                    settings.insert("pwm_device".into(), device.clone());
                    settings.insert(
                        "pwm_channel".into(),
                        pwm_channel.cloned().unwrap_or(Value::Null),
                    );
                }
                pwm = Value::Object(settings);
            }
            _ => {
                require(at_is_str && BOOL_LOCATION_RE.is_match(at), || {
                    format!(
                        "channel {owner}.{channel}: 'at' must be a %IX/%QX location, got {}",
                        repr_of(at_value)
                    )
                })?;
                require(at.starts_with("%IX") == (direction == "input"), || {
                    format!(
                        "channel {owner}.{channel}: direction {} doesn't match location {}",
                        str_repr(direction),
                        str_repr(at)
                    )
                })?;
            }
        }
        let key = (owner.to_owned(), channel.to_owned(), direction.to_owned());
        require(!seen_channels.contains(&key), || {
            format!("channel {owner}.{channel} ({direction}) declared more than once")
        })?;
        require(!seen_locations.contains(at), || {
            format!("location {} bound more than once", str_repr(at))
        })?;
        seen_channels.insert(key);
        seen_locations.insert(at.to_owned());
        if ch_kind != "health" {
            // comm_ok is the module's, not one of its pins
            channel_index(channel)?; // raises if there's no usable bit/line index
        }
        let machine_name = format!("{owner}_{channel}");
        let label_value = c.get("label");
        require(
            label_value.is_none_or(|l| l.is_null() || l.is_string()),
            || {
                format!(
                    "channel {owner}.{channel}: label must be a string or absent, got {}",
                    repr_of(label_value)
                )
            },
        )?;
        // "" means no label
        let label = label_value
            .and_then(Value::as_str)
            .filter(|l| !l.is_empty());
        // EVERY GPIO MAPPING HAS A TAG (florin, 2026-12-07: "There is no
        // mapping without a tag"): a GPIO is coded against its name - PI1,
        // GPIO17 - and no `soc_129` is made up for it. An I/O module's pin
        // may still go without one and be coded as `{module}_{pin}`.
        require(label.is_some() || on_bus.is_none(), || {
            format!(
                "channel {owner}.{channel}: a GPIO mapping needs a tag (\"label\") - the name \
                 the program uses, such as the GPIO's own"
            )
        })?;
        if let Some(label) = label {
            require(IDENT_RE.is_match(label), || {
                format!(
                    "channel {owner}.{channel}: label {} is not a valid IEC identifier \
                     (letters, digits, underscore; no leading digit)",
                    str_repr(label)
                )
            })?;
        }
        let mut ch = Map::new();
        ch.insert("owner".into(), Value::from(owner));
        ch.insert("channel".into(), Value::from(channel));
        ch.insert("direction".into(), Value::from(direction));
        ch.insert("at".into(), Value::from(at));
        ch.insert("field_name".into(), Value::from(machine_name.as_str()));
        ch.insert("label".into(), label.map_or(Value::Null, Value::from));
        // The name emitted as the located global and resolved back from
        // the compiled symbols: the label when set, else the generated
        // name (spec/adapters.md's vendor model - one tag per point).
        ch.insert(
            "symbol_name".into(),
            Value::from(label.unwrap_or(&machine_name)),
        );
        ch.insert("kind".into(), Value::from(ch_kind));
        ch.insert("pwm".into(), pwm);
        channels.push(Value::Object(ch));
    }

    // A PWM, analog or RGB line is the whole pin: on Linux, requesting a
    // PWM line as a gpio input would switch it away from the PWM
    // controller, an ADC pin read as digital is no longer an analog input,
    // and an RGB LED's line carries its pulse train and nothing else.
    let what = |ch: &Value| -> String {
        match str_field(ch, "kind") {
            "pwm" => "a PWM output".into(),
            "analog" => "an analog input".into(),
            "rgb" => "an RGB LED".into(),
            _ => format!("a digital {}", str_field(ch, "direction")),
        }
    };
    let mut first_on_line: HashMap<(&str, &str), usize> = HashMap::new();
    for (i, ch) in channels.iter().enumerate() {
        let first_index = *first_on_line
            .entry((str_field(ch, "owner"), str_field(ch, "channel")))
            .or_insert(i);
        let first = &channels[first_index];
        require(
            first_index == i
                || (str_field(first, "kind") == "digital" && str_field(ch, "kind") == "digital"),
            || {
                format!(
                    "channel {}.{}: that line is {}, so it cannot also be {}",
                    str_field(ch, "owner"),
                    str_field(ch, "channel"),
                    what(first),
                    what(ch)
                )
            },
        )?;
    }

    // A word (a PWM duty, an analog value) is two bytes, a double word (an
    // RGB colour) four, so unlike two bit addresses it can collide with a
    // location that is spelled differently: another word one byte over, or
    // a digital channel's bit inside it. Either would be two writers of one
    // byte, so refuse it by name.
    for (space, direction) in [("Q", "output"), ("I", "input")] {
        let mut taken: HashMap<u128, String> = HashMap::new();
        for ch in &channels {
            if str_field(ch, "direction") != direction {
                continue;
            }
            let kind = str_field(ch, "kind");
            let bit = kind == "digital" || kind == "health";
            let at = str_field(ch, "at");
            let spans: Vec<u128> = if bit {
                vec![digits_value(at[3..].split('.').next().unwrap_or(""))]
            } else {
                let first = digits_value(&at[3..]);
                (first..first.saturating_add(value_bytes(kind))).collect()
            };
            for byte in spans {
                let other = taken.get(&byte);
                // Digital bits share bytes with each other by design.
                require(
                    other.is_none_or(|o| bit && o.ends_with("(digital)")),
                    || {
                        format!(
                            "channel {}.{}: {at} overlaps {} at %{space}B{byte}",
                            str_field(ch, "owner"),
                            str_field(ch, "channel"),
                            other.map_or("", |o| o.strip_suffix(" (digital)").unwrap_or(o))
                        )
                    },
                )?;
                taken.insert(
                    byte,
                    format!(
                        "{}.{} {at}{}",
                        str_field(ch, "owner"),
                        str_field(ch, "channel"),
                        if bit { " (digital)" } else { "" }
                    ),
                );
            }
        }
    }

    // Every emitted located-global name must be unique; IEC is
    // case-insensitive, so fold. Catches a label colliding with another
    // channel's generated name or with another label, and names the clash.
    let mut symbols: HashMap<String, &str> = HashMap::new();
    for ch in &channels {
        let symbol_name = str_field(ch, "symbol_name");
        let clash = symbols.get(&symbol_name.to_lowercase()).copied();
        require(clash.is_none(), || {
            format!(
                "channel {}.{}: name {} collides with the symbol {} (names are case-insensitive)",
                str_field(ch, "owner"),
                str_field(ch, "channel"),
                str_repr(symbol_name),
                python_repr(&clash.map_or(Value::Null, Value::from))
            )
        })?;
        symbols.insert(symbol_name.to_lowercase(), symbol_name);
    }

    let mut out = Map::new();
    out.insert("buses".into(), Value::Object(buses));
    out.insert("io_modules".into(), Value::Object(devices));
    out.insert("channels".into(), Value::Array(channels));
    Ok(Value::Object(out))
}

// ---- the generated declarations --------------------------------------------

fn map_channels(io_map: &Value) -> &[Value] {
    io_map
        .get("channels")
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

fn object<'a>(io_map: &'a Value, key: &str) -> Option<&'a Map<String, Value>> {
    io_map.get(key).and_then(Value::as_object)
}

/// Channels grouped by (owner, direction), preserving first-seen order -
/// the grouping is what makes both the generated declarations and the
/// resulting compiled offsets contiguous per group.
fn grouped_channels(io_map: &Value) -> Vec<((String, String), Vec<&Value>)> {
    let mut groups: Vec<((String, String), Vec<&Value>)> = Vec::new();
    for ch in map_channels(io_map) {
        if str_field(ch, "kind") != "digital" {
            continue; // a PWM word is not part of a bit run
        }
        let key = (
            str_field(ch, "owner").to_owned(),
            str_field(ch, "direction").to_owned(),
        );
        match groups.iter_mut().find(|(k, _)| *k == key) {
            Some((_, chans)) => chans.push(ch),
            None => groups.push((key, vec![ch])),
        }
    }
    groups
}

fn channels_of_kind<'a>(io_map: &'a Value, kind: &str) -> Vec<&'a Value> {
    map_channels(io_map)
        .iter()
        .filter(|ch| str_field(ch, "kind") == kind)
        .collect()
}

fn iec_type(ch: &Value) -> &'static str {
    // INT rather than UINT for a duty: a program computing one does it in
    // INT arithmetic, and matiec would refuse to assign that to a UINT
    // without a conversion. The runtime clamps a negative value to 0.
    // An analog value is INT millivolts, signed for a bipolar input.
    // An RGB colour is a DWORD, so a program writes it as 16#RRGGBB.
    match str_field(ch, "kind") {
        "digital" | "health" => "BOOL",
        "rgb" => "DWORD",
        _ => "INT",
    }
}

/// The `VAR_GLOBAL ... END_VAR` ST text for this map's channels,
/// (owner, direction)-grouped for contiguity. Empty string when there are
/// no channels.
///
/// Emitted as a SINGLE line (declarations space-separated). ST is
/// free-form - newlines aren't significant - and this block is spliced
/// into a temporary copy of the user's source; keeping it to one line
/// means the splice adds no lines, so the compiler's error line numbers
/// still point at the user's own source (see [`splice_global_block`]).
pub fn generate_global_block(io_map: &Value) -> String {
    if map_channels(io_map).is_empty() {
        return String::new();
    }
    let mut ordered: Vec<&Value> = Vec::new();
    for (_, chans) in grouped_channels(io_map) {
        ordered.extend(chans);
    }
    for kind in ["pwm", "analog", "rgb", "health"] {
        ordered.extend(channels_of_kind(io_map, kind));
    }
    // The tag alone: the generated `{owner}_{channel}` it once carried as
    // a comment served nothing (florin, 2026-12-07: "I want it gone if it
    // has no function"); the address is on the line.
    let decls: Vec<String> = ordered
        .iter()
        .map(|ch| {
            format!(
                "{} AT {} : {};",
                str_field(ch, "symbol_name"),
                str_field(ch, "at"),
                iec_type(ch)
            )
        })
        .collect();
    format!("VAR_GLOBAL {} END_VAR", decls.join(" "))
}

/// Inserts the generated VAR_GLOBAL block immediately after the project's
/// `CONFIGURATION <name>` line (before any RESOURCE - where IEC puts
/// configuration globals). The splice happens on the build's temporary
/// copy of the source only; the user's project text never contains
/// generated declarations.
///
/// Inserted inline, on the CONFIGURATION line itself (no newline added),
/// so nothing below shifts down - the compiler reports errors against the
/// user's real line numbers, not the temp copy's (the block is one line;
/// see [`generate_global_block`]).
pub fn splice_global_block(source_text: &str, io_map: &Value) -> Result<String, SpecError> {
    let block = generate_global_block(io_map);
    if block.is_empty() {
        return Ok(source_text.to_owned());
    }
    let Some(m) = CONFIGURATION_RE.captures(source_text) else {
        return Err(SpecError::new(
            "io_map.json declares channels but no `CONFIGURATION <name>` line was found \
             in the project source to attach their VAR_GLOBAL block to",
        ));
    };
    let insert_at = m.get(1).map_or(0, |g| g.end());
    Ok(format!(
        "{} {}{}",
        &source_text[..insert_at],
        block,
        &source_text[insert_at..]
    ))
}

// ---- VAR_EXTERNAL injection ------------------------------------------------

// POU kinds and their END keywords. VAR_EXTERNAL is legal in PROGRAM and
// FUNCTION_BLOCK, illegal in FUNCTION (IEC purity - verified against real
// iec2c); a tag referenced in a FUNCTION is therefore a build error, not an
// injection site (spec/io-tags.md §3).
fn pou_end_re(kind: &str) -> &'static Regex {
    static END_PROGRAM: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)\bEND_PROGRAM\b").expect("END_PROGRAM"));
    static END_FUNCTION_BLOCK: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)\bEND_FUNCTION_BLOCK\b").expect("END_FUNCTION_BLOCK"));
    static END_FUNCTION: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)\bEND_FUNCTION\b").expect("END_FUNCTION"));
    match kind {
        "PROGRAM" => &END_PROGRAM,
        "FUNCTION_BLOCK" => &END_FUNCTION_BLOCK,
        _ => &END_FUNCTION,
    }
}
static POU_START_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(PROGRAM|FUNCTION_BLOCK|FUNCTION)\b").expect("POU_START_RE")
});
static FUNCTION_HEADER_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\bFUNCTION\b\s+(\w+)\s*:\s*\w+").expect("FUNCTION_HEADER_RE")
});
static PROGRAM_HEADER_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:PROGRAM|FUNCTION_BLOCK)\b\s+(\w+)").expect("PROGRAM_HEADER_RE")
});
static VAR_BLOCK_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?is)\bVAR(?:_INPUT|_OUTPUT|_IN_OUT|_EXTERNAL|_TEMP|_CONSTANT|_GLOBAL)?\b.*?\bEND_VAR\b",
    )
    .expect("VAR_BLOCK_RE")
});
static VAR_HEAD_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^\s*VAR(?:_INPUT|_OUTPUT|_IN_OUT|_EXTERNAL|_TEMP|_GLOBAL)?\b(?:\s+(?:CONSTANT|RETAIN|NON_RETAIN|PERSISTENT)\b)*",
    )
    .expect("VAR_HEAD_RE")
});
static END_VAR_TAIL_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\bEND_VAR\b\s*$").expect("END_VAR_TAIL_RE"));
static AT_WORD_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\bAT\b").expect("AT_WORD_RE"));

/// A copy of the source with comment and string-literal content blanked to
/// spaces (newlines kept), so keyword/identifier scanning never matches
/// inside a comment or a string. IEC string escape `$x` is consumed as a
/// unit, so `$'` doesn't end a single-quoted string. Same token-level
/// posture [`splice_global_block`] already relies on - the result is fed
/// to a real compiler, so any mis-scan surfaces as a compile error, never
/// a silently wrong binary (spec/io-tags.md §4).
///
/// Same length in BYTES as `text` (the Python kept the length in
/// characters): a blanked character becomes as many spaces as its UTF-8
/// encoding has bytes, so every byte offset into the result is the same
/// offset into `text`, and on a character boundary there wherever the
/// result has a character that was not blanked - which is what callers
/// slice and count lines with. For ASCII input, and for any text whose
/// comments and strings are ASCII, it equals the Python's output.
pub fn mask_st(text: &str) -> String {
    #[derive(PartialEq)]
    enum State {
        Code,
        Block,
        Line,
        Quoted(char),
    }
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let blank = |out: &mut String, c: char| {
        for _ in 0..c.len_utf8() {
            out.push(' ');
        }
    };
    let n = chars.len();
    let mut i = 0;
    let mut state = State::Code;
    while i < n {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        match state {
            State::Code => {
                if c == '(' && next == Some('*') {
                    state = State::Block;
                    out.push_str("  ");
                    i += 2;
                } else if c == '/' && next == Some('/') {
                    state = State::Line;
                    out.push_str("  ");
                    i += 2;
                } else if c == '\'' || c == '"' {
                    state = State::Quoted(c);
                    out.push(' ');
                    i += 1;
                } else {
                    out.push(c);
                    i += 1;
                }
            }
            State::Block => {
                if c == '*' && next == Some(')') {
                    out.push_str("  ");
                    i += 2;
                    state = State::Code;
                } else {
                    if c == '\n' {
                        out.push(c);
                    } else {
                        blank(&mut out, c);
                    }
                    i += 1;
                }
            }
            State::Line => {
                if c == '\n' {
                    state = State::Code;
                    out.push(c);
                } else {
                    blank(&mut out, c);
                }
                i += 1;
            }
            State::Quoted(quote) => {
                if c == '$' && i + 1 < n {
                    out.push(' ');
                    blank(&mut out, chars[i + 1]);
                    i += 2;
                } else if c == quote {
                    out.push(' ');
                    state = State::Code;
                    i += 1;
                } else {
                    if c == '\n' {
                        out.push(c);
                    } else {
                        blank(&mut out, c);
                    }
                    i += 1;
                }
            }
        }
    }
    out
}

/// The first `:` not followed by `=` (`re.search(r":(?!=)", text)`).
pub(crate) fn declaration_colon(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    (0..bytes.len()).find(|&i| bytes[i] == b':' && bytes.get(i + 1) != Some(&b'='))
}

/// The names a POU's VAR blocks declare, lowercased - the names left of
/// each declaration's `:`, never a name used in a type or an initial value
/// (`buf : INT := top_value;` declares `buf`, and REFERENCES the global
/// `top_value`). `region` is masked source ([`mask_st`]).
fn declared_names(region: &str) -> HashSet<String> {
    let mut names = HashSet::new();
    for block in VAR_BLOCK_RE.find_iter(region) {
        let body = VAR_HEAD_RE.replacen(block.as_str(), 1, "");
        let body = END_VAR_TAIL_RE.replace_all(&body, "");
        for decl in body.split(';') {
            let Some(colon) = declaration_colon(decl) else {
                continue;
            };
            let left = AT_WORD_RE.split(&decl[..colon]).next().unwrap_or("");
            for name in left.split(',') {
                let name = python_strip(name);
                if !name.is_empty() {
                    names.insert(name.to_lowercase());
                }
            }
        }
    }
    names
}

/// A global splice_external_blocks gives a POU its VAR_EXTERNAL for: one
/// of the I/O map's tags ([`io_globals`]) or one of globals.gvl's variables
/// (project_globals::parse_globals). The Python's dict, as a struct.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Global {
    pub name: String,
    /// The declared type as written (`type`), which the VAR_EXTERNAL repeats.
    pub type_text: String,
    pub constant: bool,
    /// globals.gvl's only: whether its block is RETAIN.
    pub retain: Option<bool>,
    /// globals.gvl's only: the file's 1-based line.
    pub line: Option<usize>,
    /// What it is, for a message: "I/O tag", "global variable".
    pub what: String,
    /// The file it is declared in, for a message.
    pub file: String,
}

impl Global {
    /// The Python's dict for it: `{name, type, constant, what, file}` for
    /// an I/O tag, `{name, type, constant, retain, line, what, file}` for a
    /// globals.gvl variable.
    pub fn as_dict(&self) -> Value {
        let mut map = Map::new();
        map.insert("name".into(), Value::from(self.name.as_str()));
        map.insert("type".into(), Value::from(self.type_text.as_str()));
        map.insert("constant".into(), Value::from(self.constant));
        if let Some(retain) = self.retain {
            map.insert("retain".into(), Value::from(retain));
        }
        if let Some(line) = self.line {
            map.insert("line".into(), Value::from(line));
        }
        map.insert("what".into(), Value::from(self.what.as_str()));
        map.insert("file".into(), Value::from(self.file.as_str()));
        Value::Object(map)
    }
}

/// The globals io_map.json declares, in the shape [`splice_external_blocks`]
/// takes: one per distinct symbol (case-folded, IEC identifiers being
/// case-insensitive), in channel order: BOOL, INT for a PWM duty or an
/// analog value, DWORD for an RGB colour (module docs).
pub fn io_globals(io_map: &Value) -> Vec<Global> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut out = Vec::new();
    for ch in map_channels(io_map) {
        let name = str_field(ch, "symbol_name");
        if seen.insert(name.to_lowercase()) {
            out.push(Global {
                name: name.to_owned(),
                type_text: iec_type(ch).to_owned(),
                constant: false,
                retain: None,
                line: None,
                what: "I/O tag".into(),
                file: "io_map.json".into(),
            });
        }
    }
    out
}

/// The marker every injected block carries, so a reader of the generated
/// source (and a test) can tell it from a VAR_EXTERNAL somebody wrote.
pub const EXTERNAL_MARKER: &str =
    "(* wasmplc globals - auto-injected, see io_map.json and globals.gvl *)";

fn external_block(decls: &[&Global]) -> String {
    // A SINGLE line (see generate_global_block for why): this block is
    // spliced onto the POU's own header line, before its VAR blocks/body,
    // so adding no lines keeps every statement below at its original line
    // number - the compiler's error line numbers then match the user's
    // source. A constant global is declared CONSTANT on the external side
    // too - IEC requires it, and matiec refuses the plain form.
    let mut blocks = Vec::new();
    for constant in [false, true] {
        let names: Vec<String> = decls
            .iter()
            .filter(|d| d.constant == constant)
            .map(|d| format!("{} : {};", d.name, d.type_text))
            .collect();
        if !names.is_empty() {
            let head = if constant {
                "VAR_EXTERNAL CONSTANT"
            } else {
                "VAR_EXTERNAL"
            };
            blocks.push(format!(
                "{head} {EXTERNAL_MARKER} {} END_VAR",
                names.join(" ")
            ));
        }
    }
    blocks.join(" ")
}

/// Whether `region` names `name` as a whole word, case-insensitively, and
/// not after a `.`: `motor.speed` names a member of `motor`, never the
/// global `speed` (the Python's `(?<!\.)\bNAME\b`; Rust's regex has no
/// look-behind, so the `.` is checked by hand - two matches of one
/// identifier cannot overlap, so skipping one after a `.` hides none).
fn references(region: &str, name: &str) -> bool {
    let Ok(word) = Regex::new(&format!(r"(?i)\b{}\b", regex::escape(name))) else {
        return false;
    };
    let found = word
        .find_iter(region)
        .any(|m| !region[..m.start()].ends_with('.'));
    found
}

/// Injects, into each PROGRAM/FUNCTION_BLOCK that references one of
/// `globals` ([`io_globals`] for the I/O map's tags, project_globals for
/// globals.gvl's variables), a VAR_EXTERNAL block declaring exactly the
/// globals it uses and does not already declare - so user code references
/// a global with no VAR_EXTERNAL of its own (spec/io-tags.md). Operates on
/// the build's temp source only; the CONFIGURATION splices are
/// order-independent of it. SpecError if a global is referenced inside a
/// FUNCTION (matiec forbids VAR_EXTERNAL there).
///
/// The block is inserted inline on the POU header line (one line, no
/// newline added), so the POU body isn't pushed down and the compiler's
/// error line numbers still match the user's source (spec/io-tags.md §4).
pub fn splice_external_blocks(source_text: &str, globals: &[Global]) -> Result<String, SpecError> {
    if globals.is_empty() {
        return Ok(source_text.to_owned());
    }
    // Canonical declaration per lowercased name, in the order given.
    let mut seen: HashSet<String> = HashSet::new();
    let symbols: Vec<&Global> = globals
        .iter()
        .filter(|g| seen.insert(g.name.to_lowercase()))
        .collect();

    let masked = mask_st(source_text);
    // (offset_in_source, block_text) to insert, applied high-offset-first.
    let mut inserts: Vec<(usize, String)> = Vec::new();
    let mut pos = 0;
    while let Some(m) = POU_START_RE.captures_at(&masked, pos) {
        let whole = m.get(0).expect("group 0");
        let kind = m[1].to_uppercase();
        let Some(end_m) = pou_end_re(&kind).find_at(&masked, whole.end()) else {
            break; // malformed POU - let the compiler report it
        };
        pos = end_m.end();

        // Header end (insertion point): after `NAME` for PROGRAM/FB, after
        // the `: type` for FUNCTION - before any VAR block or body.
        let header_re = if kind == "FUNCTION" {
            &FUNCTION_HEADER_RE
        } else {
            &PROGRAM_HEADER_RE
        };
        // `pattern.match(masked, start)`: the leftmost match from `start`
        // is the anchored one whenever there is an anchored one.
        let Some(hdr) = header_re
            .captures_at(&masked, whole.start())
            .filter(|h| h.get(0).is_some_and(|g| g.start() == whole.start()))
        else {
            continue;
        };
        let pou_name = &hdr[1];
        let header_end = hdr.get(0).expect("group 0").end();
        let region = &masked[header_end..end_m.start()];
        let declared = declared_names(region);

        let mut to_inject: Vec<&Global> = Vec::new();
        for g in &symbols {
            if !references(region, &g.name) {
                continue; // not referenced in this POU
            }
            if declared.contains(&g.name.to_lowercase()) {
                continue; // already declared (local var, I/O, or hand-written VAR_EXTERNAL)
            }
            if kind == "FUNCTION" {
                return Err(SpecError::new(format!(
                    "{}: {} {} is referenced in FUNCTION {} - \
                     a global is only reachable from a PROGRAM or FUNCTION_BLOCK, not a FUNCTION",
                    g.file,
                    g.what,
                    str_repr(&g.name),
                    str_repr(pou_name)
                )));
            }
            to_inject.push(g);
        }
        if !to_inject.is_empty() {
            // Leading space, no newline: the block goes onto the header's
            // own line (`PROGRAM main <block>`), so the POU body below keeps
            // its line numbers and the compiler's errors point at the
            // user's code.
            inserts.push((header_end, format!(" {}", external_block(&to_inject))));
        }
    }

    inserts.sort_by(|a, b| b.cmp(a));
    let mut out = source_text.to_owned();
    for (offset, block) in inserts {
        out.insert_str(offset, &block);
    }
    Ok(out)
}

// ---- the manifests ---------------------------------------------------------

/// The compiler uppercases every identifier; generated globals compile to
/// `CONFIG0.<NAME>` paths. Keyed by the last path segment, lowercased -
/// depth-agnostic so it doesn't care what the CONFIGURATION is called.
fn symbol_by_field_name(pi_symbols: &[Field]) -> HashMap<String, &Field> {
    let mut out = HashMap::new();
    for s in pi_symbols {
        let path = s.get("path").and_then(Value::as_str).unwrap_or("");
        let last = path.rsplit('.').next().unwrap_or(path);
        out.insert(last.to_lowercase(), s);
    }
    out
}

fn symbol_int(sym: &Field, key: &str) -> i128 {
    sym.get(key).map_or(0, int_value)
}

/// `sym["size"] != size` in Python (2.0 equals 2 there).
fn size_is(sym: &Field, size: f64) -> bool {
    sym.get("size").and_then(Value::as_f64) == Some(size)
}

/// Physical-position addressing (wasmplc-core/spec/abi.md §5b): a
/// device/direction group occupies one byte-aligned block, and each
/// channel sits at its physical index within it - a GPIO line number, an
/// I2C device pin (the channel name's trailing digits, `channel_index`,
/// which the caller also emits as this run's `lines`/`bits`). So a
/// channel's compiled absolute bit must equal `block_base_bit +
/// physical_index`, and the block base must be byte-aligned (blocks never
/// straddle a byte). That makes each channel's address stable:
/// adding/removing a sibling shifts nobody, because position is derived
/// from the physical index, not a dense counter. Emitted as a
/// `line_indexed` run so the driver places channel i at bit
/// base_offset*8 + lines[i].
fn line_indexed_run(
    channels: &[&Value],
    symbol_by_name: &HashMap<String, &Field>,
) -> Result<Map<String, Value>, SpecError> {
    let mut bases: BTreeSet<i128> = BTreeSet::new();
    for ch in channels {
        // Resolve by the emitted located-global name (the label when set,
        // else the generated name) - that's what the compiler compiled and
        // what the symbol extraction reports.
        let symbol_name = str_field(ch, "symbol_name");
        let Some(sym) = symbol_by_name.get(&symbol_name.to_lowercase()) else {
            return Err(SpecError::new(format!(
                "io_map.json: channel global {} not found among compiled located \
                 variables - splice_global_block should have declared it; was the build run without the splice?",
                str_repr(symbol_name)
            )));
        };
        if !sym.contains_key("bit") {
            return Err(SpecError::new(format!(
                "io_map.json: channel global {} compiled without a bit index - \
                 io_map channels must be %IX/%QX bit locations",
                str_repr(symbol_name)
            )));
        }
        let phys = channel_index(str_field(ch, "channel"))? as i128;
        let abs_bit = symbol_int(sym, "offset") * 8 + symbol_int(sym, "bit");
        let base_bit = abs_bit - phys;
        if base_bit < 0 || base_bit % 8 != 0 {
            return Err(SpecError::new(format!(
                "io_map.json: channel {} is at bit {abs_bit}, which isn't its \
                 physical index {phys} within a byte-aligned block - each channel's address must be \
                 its line/pin number within the owner's block. Re-run the Workbench's I/O map allocator.",
                str_repr(symbol_name)
            )));
        }
        bases.insert(base_bit);
    }
    if bases.len() != 1 {
        return Err(SpecError::new(
            "io_map.json: this device/direction's channels don't share one byte-aligned block \
             (each channel's bit must be its physical index within the block) - re-run the \
             Workbench's I/O map allocator.",
        ));
    }
    let base = bases.into_iter().next().unwrap_or(0);
    let mut run = Map::new();
    run.insert("base_offset".into(), int_json(base / 8));
    run.insert("count".into(), Value::from(channels.len()));
    run.insert("size".into(), Value::from(1));
    run.insert("line_indexed".into(), Value::Bool(true));
    Ok(run)
}

fn int_json(n: i128) -> Value {
    i64::try_from(n)
        .map(Value::from)
        .or_else(|_| u64::try_from(n).map(Value::from))
        .unwrap_or_else(|_| Value::from(n as f64))
}

fn module_fields(name: &str, device: &Value, bus: &Value) -> Vec<(&'static str, Value)> {
    let field = |key: &str| device.get(key).cloned().unwrap_or(Value::Null);
    vec![
        ("bus", field("bus")),
        ("kind", bus.get("kind").cloned().unwrap_or(Value::Null)),
        (
            "bus_params",
            bus.get("params").cloned().unwrap_or(Value::Null),
        ),
        ("io_module", Value::from(name)),
        ("descriptor", field("descriptor")),
        ("driver", field("driver")),
        ("io_module_params", field("params")),
        ("refresh_hz", field("refresh_hz")),
    ]
}

/// The presence-only manifest for the I/O-module monitor
/// (wasmplc-runtime-linux/spec/scan-engine-protocol.md `monitor`): the same
/// entry shape [`generate_io_manifest`] emits, MINUS the input/output runs.
///
/// Two differences from its sibling, and both are the point:
///
/// It takes no `pi_symbols`, because there is no compiled program and so
/// no process image to place channels in. That is what makes a monitor
/// possible at all before a build has ever run - the manifest is
/// derivable from io_map.json alone.
///
/// It iterates DEVICES, not channels. A device the user just added has no
/// channels yet, and "is that board actually on the bus?" is precisely
/// the question they have at that moment; keying off channels the way the
/// build does would report nothing until the map was finished.
///
/// gpio buses are excluded: presence there would mean claiming lines, and
/// requesting an output line drives it - a write the monitor must not do
/// (the scan engine skips them anyway; not emitting them keeps the two
/// ends agreeing about why).
pub fn generate_monitor_manifest(io_map: &Value) -> Vec<Value> {
    let empty = Map::new();
    let modules = object(io_map, "io_modules").unwrap_or(&empty);
    let buses = object(io_map, "buses").unwrap_or(&empty);
    let mut names: Vec<&String> = modules.keys().collect();
    names.sort();
    let mut entries = Vec::new();
    for name in names {
        let device = &modules[name];
        let Some(bus) = buses.get(str_field(device, "bus")) else {
            continue;
        };
        if str_field(bus, "kind") == "gpio" {
            continue;
        }
        let entry: Map<String, Value> = module_fields(name, device, bus)
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v))
            .collect();
        entries.push(Value::Object(entry));
    }
    entries
}

/// `entries.setdefault(owner, {})`, entries kept in first-seen order.
fn entry_for<'a>(
    entries: &'a mut Vec<(String, Map<String, Value>)>,
    owner: &str,
) -> &'a mut Map<String, Value> {
    let index = match entries.iter().position(|(k, _)| k == owner) {
        Some(index) => index,
        None => {
            entries.push((owner.to_owned(), Map::new()));
            entries.len() - 1
        }
    };
    &mut entries[index].1
}

fn set_default(entry: &mut Map<String, Value>, key: &str, value: Value) {
    if !entry.contains_key(key) {
        entry.insert(key.to_owned(), value);
    }
}

fn module_entry<'a>(
    entries: &'a mut Vec<(String, Map<String, Value>)>,
    io_map: &Value,
    owner: &str,
) -> &'a mut Map<String, Value> {
    let entry = entry_for(entries, owner);
    let null = Value::Null;
    let device = io_map
        .get("io_modules")
        .and_then(|m| m.get(owner))
        .unwrap_or(&null);
    let bus = io_map
        .get("buses")
        .and_then(|b| b.get(str_field(device, "bus")))
        .unwrap_or(&null);
    for (key, value) in module_fields(owner, device, bus) {
        set_default(entry, key, value);
    }
    // Said only when on: a map without them emits what it always did.
    for flag in ["clear_invalid_inputs", "fault_on_loss"] {
        if device.get(flag).is_some_and(counts_as_true) {
            set_default(entry, flag, Value::Bool(true));
        }
    }
    entry
}

fn gpio_entry<'a>(
    entries: &'a mut Vec<(String, Map<String, Value>)>,
    io_map: &Value,
    owner: &str,
) -> &'a mut Map<String, Value> {
    let entry = entry_for(entries, owner);
    set_default(entry, "bus", Value::from(owner));
    set_default(entry, "kind", Value::from("gpio"));
    let params = io_map
        .get("buses")
        .and_then(|b| b.get(owner))
        .and_then(|b| b.get("params"))
        .cloned()
        .unwrap_or(Value::Null);
    set_default(entry, "bus_params", params);
    entry
}

fn push_item(entry: &mut Map<String, Value>, key: &str, item: Value) {
    if let Value::Array(items) = entry
        .entry(key.to_owned())
        .or_insert_with(|| Value::Array(Vec::new()))
    {
        items.push(item);
    }
}

/// Returns the wasmplc.io entries (wasmplc-core/spec/abi.md §5b) - empty
/// for an empty map. `pi_symbols` is the already-offset-resolved symbol
/// list from the symbol extraction (reused, not re-derived, so this and
/// wasmplc.symbols can never disagree about where a channel landed).
pub fn generate_io_manifest(io_map: &Value, pi_symbols: &[Field]) -> Result<Vec<Value>, SpecError> {
    if map_channels(io_map).is_empty() {
        return Ok(Vec::new());
    }
    let symbol_by_name = symbol_by_field_name(pi_symbols);
    let mut entries: Vec<(String, Map<String, Value>)> = Vec::new();
    let is_module =
        |owner: &str| object(io_map, "io_modules").is_some_and(|m| m.contains_key(owner));

    for ((owner, direction), chans) in grouped_channels(io_map) {
        let mut run = line_indexed_run(&chans, &symbol_by_name)?;
        let indices = chans
            .iter()
            .map(|ch| channel_index(str_field(ch, "channel")).map(|i| int_json(i as i128)))
            .collect::<Result<Vec<Value>, SpecError>>()?;
        let entry = if is_module(&owner) {
            run.insert("bits".into(), Value::Array(indices));
            module_entry(&mut entries, io_map, &owner)
        } else {
            run.insert("lines".into(), Value::Array(indices));
            gpio_entry(&mut entries, io_map, &owner)
        };
        // "input" -> "inputs", "output" -> "outputs"
        entry.insert(format!("{direction}s"), Value::Object(run));
    }

    for (kind, size, refusal) in [
        (
            "pwm",
            2.0,
            "PWM channel global {} did not compile to a 2-byte word - \
             splice_global_block should have declared it as INT AT %QW",
        ),
        (
            "analog",
            2.0,
            "analog channel global {} did not compile to a 2-byte word - \
             splice_global_block should have declared it as INT AT %IW",
        ),
        (
            "rgb",
            4.0,
            "RGB LED global {} did not compile to a 4-byte double word - \
             splice_global_block should have declared it as DWORD AT %QD",
        ),
    ] {
        let mut chans = channels_of_kind(io_map, kind);
        let mut keyed = Vec::with_capacity(chans.len());
        for ch in chans.drain(..) {
            keyed.push((channel_index(str_field(ch, "channel"))?, ch));
        }
        keyed.sort_by_key(|(index, _)| *index); // stable, as sorted() is
        for (index, ch) in keyed {
            let symbol_name = str_field(ch, "symbol_name");
            let sym = symbol_by_name
                .get(&symbol_name.to_lowercase())
                .filter(|s| !s.contains_key("bit") && size_is(s, size));
            let Some(sym) = sym else {
                return Err(SpecError::new(format!(
                    "io_map.json: {}",
                    refusal.replacen("{}", &str_repr(symbol_name), 1)
                )));
            };
            let mut item = Map::new();
            item.insert("line".into(), int_json(index as i128));
            item.insert(
                "offset".into(),
                sym.get("offset").cloned().unwrap_or(Value::Null),
            );
            if kind == "pwm" {
                if let Some(settings) = ch.get("pwm").and_then(Value::as_object) {
                    for (k, v) in settings {
                        item.insert(k.clone(), v.clone());
                    }
                }
            }
            push_item(
                gpio_entry(&mut entries, io_map, str_field(ch, "owner")),
                kind,
                Value::Object(item),
            );
        }
    }

    for ch in channels_of_kind(io_map, "health") {
        let symbol_name = str_field(ch, "symbol_name");
        let Some(sym) = symbol_by_name
            .get(&symbol_name.to_lowercase())
            .filter(|s| s.contains_key("bit"))
        else {
            return Err(SpecError::new(format!(
                "io_map.json: health channel global {} did not compile to a \
                 bit - splice_global_block should have declared it as BOOL AT %IX",
                str_repr(symbol_name)
            )));
        };
        let mut health = Map::new();
        health.insert(
            "base_offset".into(),
            sym.get("offset").cloned().unwrap_or(Value::Null),
        );
        health.insert(
            "base_bit".into(),
            sym.get("bit").cloned().unwrap_or(Value::Null),
        );
        health.insert("count".into(), Value::from(1));
        health.insert("size".into(), Value::from(1));
        module_entry(&mut entries, io_map, str_field(ch, "owner"))
            .insert("health".into(), Value::Object(health));
    }

    entries.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(entries
        .into_iter()
        .map(|(_, entry)| Value::Object(entry))
        .collect())
}

// ---------------------------------------------------------------------------
// "What happens to this output if the controller stops existing?"
//
// The scan watchdog made process death routine (TODO.md), so this is a
// question every project now has, and it is answerable from io_map alone -
// which matters, because the toolchain never reads the catalog (§4). The
// bus kind and the device's driver/params carry everything needed.
//
// Nothing here blocks a build. Plenty of devices genuinely do not care,
// and a toolchain that refuses them would be wrong; the point is that the
// person wiring a device should not have to already know this to find out.

/// `int(value or 0)` in Python, as a truth: whether a CiA 401 error mode is
/// configured. Where Python's int() would raise (a word, a list, an
/// infinity) the build died with a traceback; here it counts as none.
fn error_mode_is_set(value: Option<&Value>) -> bool {
    let Some(value) = value.filter(|v| counts_as_true(v)) else {
        return false;
    };
    match value {
        Value::Bool(b) => *b,
        Value::Number(n) if n.is_f64() => n.as_f64().is_some_and(|f| f.trunc() != 0.0),
        Value::Number(_) => true, // a nonzero int (counts_as_true)
        Value::String(s) => python_int_of_text(s).is_some_and(|n| n != 0),
        _ => false,
    }
}

/// None when this owner's outputs have a defined state on loss of the
/// controller; otherwise a short reason why they do not.
fn output_safe_state(owner: &str, io_map: &Value) -> Option<String> {
    if object(io_map, "buses").is_some_and(|b| b.contains_key(owner)) {
        // only gpio channels attach straight to a bus
        return Some(
            "gpio: releasing a line reverts it to an input, i.e. high-impedance - \
             what the field sees is decided by the board's pull resistors, and an \
             active-low relay input with a pull-up energizes"
                .into(),
        );
    }
    let null = Value::Null;
    let device = io_map
        .get("io_modules")
        .and_then(|m| m.get(owner))
        .unwrap_or(&null);
    let driver = str_field(device, "driver");
    let params = device.get("params").unwrap_or(&null);

    if driver == "i2c-raspihats" {
        // Absent means enabled since 2026-08-07 (spec/drivers.md §5a), so
        // this only fires for a project that turned it off deliberately.
        let enabled = params.get("cwdt_enabled").is_none_or(counts_as_true);
        return (!enabled).then(|| {
            "the board's communication watchdog is disabled for this device, so it holds \
             its last outputs when the controller stops talking"
                .into()
        });
    }
    if driver == "canopen" {
        // CiA 401: error mode is a per-bit mask; zero means every output
        // keeps its value on an error (spec/canopen.md).
        return (!error_mode_is_set(params.get("error_mode"))).then(|| {
            "no CiA 401 error mode is configured for this slave, so its outputs keep their \
             last values when the master stops"
                .into()
        });
    }
    Some(format!(
        "driver {} has no loss-of-controller behaviour - the board holds \
         whatever was last written to it",
        str_repr(driver)
    ))
}

/// One line per distinct reason, naming the outputs it applies to.
pub fn output_safe_state_warnings(io_map: &Value) -> Vec<String> {
    let mut by_reason: Vec<(String, Vec<String>)> = Vec::new();
    let mut add =
        |reason: String, names: Vec<String>| match by_reason.iter_mut().find(|(r, _)| *r == reason)
        {
            Some((_, existing)) => existing.extend(names),
            None => by_reason.push((reason, names)),
        };
    let name_of = |c: &Value| format!("{}.{}", str_field(c, "owner"), str_field(c, "channel"));
    for c in map_channels(io_map) {
        let kind = str_field(c, "kind");
        if str_field(c, "direction") != "output" || kind == "pwm" || kind == "rgb" {
            continue;
        }
        if let Some(reason) = output_safe_state(str_field(c, "owner"), io_map) {
            add(reason, vec![name_of(c)]);
        }
    }

    let pwm: Vec<String> = channels_of_kind(io_map, "pwm")
        .into_iter()
        .map(name_of)
        .collect();
    if !pwm.is_empty() {
        // The gpio reason above covers a released line; a PWM channel is
        // worse, because nothing releases it - the PWM controller keeps
        // the waveform going on its own (spec/pwm.md §2, bench 2026-10-25),
        // until a restarted runtime stops it from its ledger.
        add(
            "pwm: if the controller process dies, the PWM controller keeps running at the last \
             duty until the runtime restarts - and for good if it does not come back"
                .into(),
            pwm,
        );
    }

    let rgb: Vec<String> = channels_of_kind(io_map, "rgb")
        .into_iter()
        .map(name_of)
        .collect();
    if !rgb.is_empty() {
        // The pixel latches what it was last sent; a released line sends
        // nothing more, so it stays lit until it loses power.
        add(
            "rgb: an RGB LED keeps the last colour it was sent until it loses power".into(),
            rgb,
        );
    }

    by_reason
        .into_iter()
        .map(|(reason, names)| {
            let shown = names[..names.len().min(6)].join(", ")
                + &if names.len() > 6 {
                    format!(", and {} more", names.len() - 6)
                } else {
                    String::new()
                };
            format!("{} output(s) - {shown} - {reason}", names.len())
        })
        .collect()
}
