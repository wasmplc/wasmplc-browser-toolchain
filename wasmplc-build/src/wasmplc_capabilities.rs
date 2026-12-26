//! wasmplc_capabilities - one comparison, for every kind of target
//! (../wasmplc_capabilities.py, function for function).
//!
//! A deploy can fail for reasons nobody finds out about until the artifact
//! is on the device: an `.aot` built against a different WAMR generation
//! refuses to load as "unknown binary version", a project using i2c lands on
//! firmware whose devicetree never enabled it, a process image outgrows a
//! controller's fixed mirror. Every one of those is knowable BEFORE the
//! artifact is shipped, from what the target already says about itself.
//!
//! **The target's answer has one schema regardless of how it arrived.** A
//! Linux tier reports it in `GET /info.capabilities` (spec/API.md §2), where
//! the scan engine's `caps` op fills the runtime half. A controller reports
//! the same field names over its console as `WASMPLC CAPS`
//! (wasmplc-runtime-zephyr/spec/zephyr-controller.md §8.1) and the
//! engineering server transcribes - which is not a temporary arrangement: an
//! ESP32-S3-N8 cannot host TLS and is reached over a cable for good. And a
//! controller DESCRIPTOR answers a subset of the same questions with no
//! device present at all (`controller_capabilities`). So this file compares
//! JSON objects, never devices, and there is exactly one of it.
//!
//! **It lives in the toolchain because both callers need it and only one of
//! them is the engineering server.** The build asks "is this project
//! consistent with the controller it says it targets", which a descriptor
//! answers offline; the engineering server asks "will this artifact load on
//! that device", which only the device answers. Same comparison, two inputs.
//!
//! **Not knowing is reported, not silently passed.** A target that cannot
//! answer a question yields an advisory finding rather than nothing: a check
//! that quietly skips is how the broken artifact ships, and a check that
//! refuses on silence makes every older engineering server undeployable.
//!
//! Pure throughout - JSON in, findings out. Anything that reads a device
//! belongs to its caller. The server's own copy is
//! server/src/capability_rules.rs, which this is ported from: both are held
//! to the Python by server/tests/capability-vectors.json (this crate's
//! tests/wasmplc_capabilities_vectors.rs reads it too).
//!
//! WHAT ARRIVES IS READ AS PYTHON READ IT, because a device or a page may
//! send any JSON and the answers are the same only if the reading is:
//! `true` is the whole number 1, an empty list is as good as none, a text
//! where a list belongs is its letters. Where the Python gave up on a
//! shape (it raised) this goes on without the part it cannot read; each
//! such case is a vector with `rust_instead` that says so.
//!
//! Public API (Python name -> Rust):
//! - `Finding` (dataclass `code, message, blocking`, `as_dict()`) ->
//!   [`Finding`] with `code`, `message`, `blocking`, [`Finding::as_dict`].
//! - `check(target, *, producer=None, needs=None)` ->
//!   [`check`]`(&Map, Option<&Map>, Option<&Map>) -> Vec<Finding>`.
//! - `rgb_of_io`, `analog_of_io`, `pwm_of_io`, `gpio_lines_of_io` ->
//!   [`rgb_of_io`], [`analog_of_io`], [`pwm_of_io`], [`gpio_lines_of_io`]
//!   (`&Value -> Vec<Value>`; a gpio line is `[chip, line]`).
//! - `from_console_line(line)` -> [`from_console_line`]`(&str) ->
//!   Result<Value, CapsLineError>`: `{platform, controller, capabilities,
//!   runtime, versions}`.
//! - `expand_pins(descriptor)` -> [`expand_pins`]`(&Map) -> Map`.
//! - `controller_capabilities(descriptor)` -> [`controller_capabilities`]
//!   `(&Map) -> Map` (a `pwm.lines` key is the line's number as text, as
//!   JSON writes Python's int keys).
//! - `project_needs(io_map)` -> [`project_needs`]`(Option<&Value>) -> Map`.
//! - `aot_target_for(artifact, archs)` -> [`aot_target_for`]
//!   `(&Map, &Map) -> Option<String>`.
//! - `MEMORY_BEYOND_LINEAR`, `INTERPRETED_PER_FILE_BYTE` -> the constants.
//! - `linear_memory_bytes`, `program_memory_needs`, `memory_warning` ->
//!   [`linear_memory_bytes`]`(&[u8]) -> Option<u64>`,
//!   [`program_memory_needs`]`(&[u8], bool) -> Option<u64>`,
//!   [`memory_warning`]`(&[u8], bool, Option<&Value>) -> Option<Finding>`.
//! - `summary(findings)` -> [`summary`]`(&[Finding]) -> Value`.
//! - The private `_check_pwm`, `_check_analog`, `_check_rgb` are public
//!   here as [`check_pwm`], [`check_analog`], [`check_rgb`] (the vectors
//!   call them alone).
//!
//! Python's `str()` of a JSON value, which the toolchain's messages are
//! written with, is here too: [`python_str`] (beside modkit's
//! `python_text::python_repr`), with [`counts_as_true`] for Python's truth
//! and [`python_equals`] for its `==`.

use std::cmp::Ordering;

use serde_json::{json, Map, Value};
use wasmplc_modkit::python_text::{python_repr, str_repr};

// ---- JSON, read as Python reads it ---------------------------------------

/// Whether Python takes the value for true: not `null`, `false`, zero, or
/// anything empty.
pub fn counts_as_true(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64() != Some(0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(members) => !members.is_empty(),
    }
}

/// A value that is there and is not `null`: to Python both are None.
fn said(value: Option<&Value>) -> Option<&Value> {
    value.filter(|value| !value.is_null())
}

/// A value that is there and counts as true.
fn said_true(value: Option<&Value>) -> Option<&Value> {
    value.filter(|value| counts_as_true(value))
}

fn object(value: Option<&Value>) -> Option<&Map<String, Value>> {
    value.and_then(Value::as_object)
}

/// The items of a list; none for anything else.
fn listed(value: Option<&Value>) -> &[Value] {
    value
        .and_then(Value::as_array)
        .map_or(&[], |items| items.as_slice())
}

/// A number as Python has two of: whole, of any size, or with a fraction.
enum Amount {
    Whole(i128),
    Fraction(f64),
}

/// The number a value is. `true` and `false` are 1 and 0, as in Python.
fn amount(value: &Value) -> Option<Amount> {
    match value {
        Value::Bool(flag) => Some(Amount::Whole(i128::from(*flag))),
        Value::Number(number) => {
            if let Some(whole) = number.as_i64() {
                Some(Amount::Whole(whole.into()))
            } else if let Some(whole) = number.as_u64() {
                Some(Amount::Whole(whole.into()))
            } else {
                number.as_f64().map(Amount::Fraction)
            }
        }
        _ => None,
    }
}

/// The whole number a value is - what Python's `isinstance(x, int)` lets
/// through, `true` and `false` among them.
fn whole_number(value: &Value) -> Option<i128> {
    match amount(value)? {
        Amount::Whole(whole) => Some(whole),
        Amount::Fraction(_) => None,
    }
}

/// A value that is a whole number, as it was given.
fn if_whole(value: Option<&Value>) -> Option<&Value> {
    value.filter(|value| whole_number(value).is_some())
}

/// A whole number against one with a fraction, exactly: through `f64` two
/// large whole numbers would both equal the one between them, and that is
/// no order to sort by.
fn whole_against_fraction(whole: i128, fraction: f64) -> Ordering {
    // Past what an i128 holds.
    if fraction >= 1.0e38 {
        return Ordering::Less;
    }
    if fraction <= -1.0e38 {
        return Ordering::Greater;
    }
    let floor = fraction.floor();
    match whole.cmp(&(floor as i128)) {
        Ordering::Equal if fraction > floor => Ordering::Less,
        order => order,
    }
}

fn amounts_in_order(left: &Amount, right: &Amount) -> Ordering {
    match (left, right) {
        (Amount::Whole(left), Amount::Whole(right)) => left.cmp(right),
        (Amount::Whole(left), Amount::Fraction(right)) => whole_against_fraction(*left, *right),
        (Amount::Fraction(left), Amount::Whole(right)) => {
            whole_against_fraction(*right, *left).reverse()
        }
        // JSON has no number that is not one.
        (Amount::Fraction(left), Amount::Fraction(right)) => {
            left.partial_cmp(right).unwrap_or(Ordering::Equal)
        }
    }
}

/// Python's `==`: 1, 1.0 and `true` are the same, a text is only ever a
/// text, lists and objects by what is in them.
fn is_same(left: &Value, right: &Value) -> bool {
    match (amount(left), amount(right)) {
        (Some(left), Some(right)) => amounts_in_order(&left, &right) == Ordering::Equal,
        (None, None) => match (left, right) {
            (Value::Null, Value::Null) => true,
            (Value::String(left), Value::String(right)) => left == right,
            (Value::Array(left), Value::Array(right)) => {
                left.len() == right.len()
                    && left
                        .iter()
                        .zip(right)
                        .all(|(left, right)| is_same(left, right))
            }
            (Value::Object(left), Value::Object(right)) => {
                left.len() == right.len()
                    && left.iter().all(|(key, value)| {
                        right.get(key).is_some_and(|other| is_same(value, other))
                    })
            }
            _ => false,
        },
        _ => false,
    }
}

/// Python's `==` between two JSON values: `1`, `1.0` and `true` are one
/// value, a text is only ever a text.
pub fn python_equals(left: &Value, right: &Value) -> bool {
    is_same(left, right)
}

/// Python's `<` and `>`, or None where Python has no order and raises: a
/// number against a text, anything against `null`, two objects.
fn in_python_order(left: &Value, right: &Value) -> Option<Ordering> {
    match (left, right) {
        (Value::String(left), Value::String(right)) => Some(left.cmp(right)),
        (Value::Array(left), Value::Array(right)) => {
            match left
                .iter()
                .zip(right)
                .find(|(left, right)| !is_same(left, right))
            {
                Some((left, right)) => in_python_order(left, right),
                None => Some(left.len().cmp(&right.len())),
            }
        }
        _ => Some(amounts_in_order(&amount(left)?, &amount(right)?)),
    }
}

fn is_above(left: &Value, right: &Value) -> bool {
    in_python_order(left, right) == Some(Ordering::Greater)
}

fn is_below(left: &Value, right: &Value) -> bool {
    in_python_order(left, right) == Some(Ordering::Less)
}

/// An order for any two values: Python's where it has one, and where it
/// has none (it raises) by kind - nothing, numbers, texts, lists, objects.
fn in_some_order(left: &Value, right: &Value) -> Ordering {
    fn kind(value: &Value) -> u8 {
        match value {
            Value::Null => 0,
            Value::Bool(_) | Value::Number(_) => 1,
            Value::String(_) => 2,
            Value::Array(_) => 3,
            Value::Object(_) => 4,
        }
    }
    match (left, right) {
        (Value::Array(left), Value::Array(right)) => left
            .iter()
            .zip(right)
            .map(|(left, right)| in_some_order(left, right))
            .find(|order| *order != Ordering::Equal)
            .unwrap_or_else(|| left.len().cmp(&right.len())),
        _ => in_python_order(left, right).unwrap_or_else(|| kind(left).cmp(&kind(right))),
    }
}

/// Python's `sorted`: what is the same stays in the order it came.
fn in_order(mut values: Vec<Value>) -> Vec<Value> {
    values.sort_by(in_some_order);
    values
}

/// Python's `set`, in the order the values came: the first of those that
/// are the same is the one kept.
fn distinct(values: Vec<Value>) -> Vec<Value> {
    let mut kept: Vec<Value> = Vec::new();
    for value in values {
        if !kept.iter().any(|other| is_same(other, &value)) {
            kept.push(value);
        }
    }
    kept
}

/// What Python goes through when it loops over a value: a list's items, a
/// text's letters, an object's keys. Nothing for a number, on which it
/// raises.
fn members(value: Option<&Value>) -> Vec<Value> {
    match value {
        Some(Value::Array(items)) => items.clone(),
        Some(Value::String(text)) => text
            .chars()
            .map(|letter| json!(letter.to_string()))
            .collect(),
        Some(Value::Object(members)) => members.keys().map(|key| json!(key)).collect(),
        _ => Vec::new(),
    }
}

fn is_among(value: &Value, values: &[Value]) -> bool {
    values.iter().any(|other| is_same(other, value))
}

/// A value as Python puts it into a sentence (`str`, `f"{x}"`): a text as
/// it is, anything else as `repr` writes it - `None`, `True`, `2.0`.
pub fn python_str(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => python_repr(other),
    }
}

fn as_text(value: &Value) -> String {
    python_str(value)
}

/// The same for a value that may not be there: `None`.
fn as_text_or_none(value: Option<&Value>) -> String {
    value.map_or_else(|| "None".to_owned(), as_text)
}

fn joined(values: &[Value]) -> String {
    let texts: Vec<String> = values.iter().map(as_text).collect();
    texts.join(", ")
}

/// Lines as a sentence names them, lowest first: `GPIO 12, GPIO 18`.
fn lines_named(lines: Vec<Value>) -> String {
    let named: Vec<String> = in_order(lines)
        .iter()
        .map(|line| format!("GPIO {}", as_text(line)))
        .collect();
    named.join(", ")
}

// ---- findings --------------------------------------------------------------

/// One reason a deploy would fail, or one thing that could not be
/// checked. `blocking` is the whole distinction a caller acts on: a
/// blocking finding means the program is known not to work on this
/// target, anything else is something a person may want to see.
#[derive(Debug, Clone, PartialEq)]
pub struct Finding {
    pub code: String,
    pub message: String,
    pub blocking: bool,
}

impl Finding {
    pub fn refusing(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            blocking: true,
        }
    }

    pub fn advisory(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            blocking: false,
        }
    }

    /// As the API sends one (`as_dict`).
    pub fn as_dict(&self) -> Value {
        json!({"code": self.code, "message": self.message, "blocking": self.blocking})
    }
}

/// What an API response carries: a verdict and the reasons.
///
/// `ok` is false only for BLOCKING findings: an advisory one still leaves
/// a deploy that works, and a page that greys the button on "could not
/// check" would make every older device undeployable.
pub fn summary(findings: &[Finding]) -> Value {
    json!({
        "ok": !findings.iter().any(|finding| finding.blocking),
        "findings": findings.iter().map(Finding::as_dict).collect::<Vec<_>>(),
    })
}

// ---- the comparison --------------------------------------------------------

/// A GPIO chip as one name: `/dev/gpiochip0` and `gpiochip0` are the same
/// chip, and a board's flat `soc` is just that.
fn chip_name(chip: Option<&Value>) -> Option<&str> {
    let chip = chip?.as_str().filter(|chip| !chip.is_empty())?;
    Some(chip.rsplit('/').next().unwrap_or(chip))
}

/// A target's capabilities against what would be deployed.
///
/// `target` is the target's `capabilities` object, from any transport.
///
/// `producer` is what this server's toolchain emits, when an AOT artifact
/// is on the table: `{aot_archs, wamr, aot_format}`. None for a portable
/// `.wasm`, which is bound to none of them. `aot_archs` holds device
/// architectures, not wamrc target names: a device answers with the
/// former.
///
/// `needs` is what the project requires, as `project_needs` and
/// `artifact_needs` give it: `{buses, pi_bytes, program_bytes, gpio_lines,
/// pwm, analog, rgb, io_modules, io_loss}`, any of them absent.
///
/// Blocking findings come first, each kind in the order it was found.
pub fn check(
    target: &Map<String, Value>,
    producer: Option<&Map<String, Value>>,
    needs: Option<&Map<String, Value>>,
) -> Vec<Finding> {
    let nothing = Map::new();
    let producer = producer.unwrap_or(&nothing);
    let needs = needs.unwrap_or(&nothing);
    let mut findings: Vec<Finding> = Vec::new();

    // THE ARTIFACT, if one is being compiled for this target. All three
    // are EXACTLY equal or not: an .aot is bound to one target, one WAMR
    // and one format version, and "newer is fine" is not a property AOT
    // has.
    if !producer.is_empty() {
        let artifact = object(target.get("artifact"));
        let of_artifact = |key: &str| said(artifact.and_then(|artifact| artifact.get(key)));
        match of_artifact("arch") {
            None => findings.push(Finding::advisory(
                "ARCH_UNKNOWN",
                "the target does not report its architecture, so an AOT artifact cannot be \
                 matched to it",
            )),
            // NOT blocking: a .wasm runs anywhere. What is lost is speed,
            // and the choice is to deploy interpreted, not to give up.
            Some(arch) if !is_among(arch, &members(producer.get("aot_archs"))) => {
                findings.push(Finding::advisory(
                    "ARCH_NO_AOT",
                    format!(
                        "this engineering server cannot compile AOT for {}; a deploy would be \
                         interpreted",
                        python_repr(arch)
                    ),
                ))
            }
            Some(_) => {}
        }
        for (key, label) in [
            ("wamr", "WAMR version"),
            ("aot_format", "AOT format version"),
        ] {
            let (Some(emitted), Some(accepted)) = (said(producer.get(key)), of_artifact(key))
            else {
                continue;
            };
            if !is_same(emitted, accepted) {
                // The two are named the wrong way round, as the Python
                // server names them: the sentence is its sentence.
                findings.push(Finding::refusing(
                    format!("{}_MISMATCH", key.to_uppercase()),
                    format!(
                        "{label}: this engineering server emits {} != {} accepted by the target \
                         - the artifact would be refused at load as an unknown binary version",
                        python_repr(accepted),
                        python_repr(emitted)
                    ),
                ));
            }
        }
    }

    // THE BUSES the project uses. On a controller this is a FIRMWARE
    // fact: devicetree decides which peripherals exist and is baked into
    // the image, so a project can ask for a bus the firmware does not
    // have.
    let wanted = members(said_true(needs.get("buses")));
    if !wanted.is_empty() {
        match said(target.get("buses")) {
            None => findings.push(Finding::advisory(
                "BUSES_UNKNOWN",
                format!(
                    "the target does not report which buses it can drive, so a project using {} \
                     cannot be checked",
                    joined(&in_order(wanted))
                ),
            )),
            Some(driven) => {
                let driven = members(Some(driven));
                let missing: Vec<Value> = distinct(wanted)
                    .into_iter()
                    .filter(|bus| !is_among(bus, &driven))
                    .collect();
                if !missing.is_empty() {
                    let driven = joined(&in_order(driven));
                    findings.push(Finding::refusing(
                        "BUS_UNSUPPORTED",
                        format!(
                            "the target has no driver for {} (it drives {})",
                            joined(&in_order(missing)),
                            if driven.is_empty() {
                                "nothing"
                            } else {
                                &driven
                            }
                        ),
                    ));
                }
            }
        }
    }

    // A LINE THE DEVICE KEEPS FOR ITSELF: the power-fail signal (wasmplc
    // spec/retain.md §5) is held by the runtime, so a program that maps
    // the same line would be refused at load in words about a busy line,
    // or, on a board, take the pin from under the interrupt. Said here, by
    // name, before a byte is sent.
    let retain = object(target.get("retain"));
    let of_retain = |key: &str| retain.and_then(|retain| retain.get(key));
    let kept_line = if_whole(of_retain("power_fail_line"))
        .filter(|line| whole_number(line).is_some_and(|line| line >= 0));
    if let (Some("declared"), Some(kept_line)) =
        (of_retain("power_fail").and_then(Value::as_str), kept_line)
    {
        let kept_chip = chip_name(of_retain("power_fail_chip"));
        for mapped in listed(needs.get("gpio_lines")) {
            // A line is `[chip, line]`, the chip `null` when the map does
            // not say.
            let Some([chip, line]) = mapped.as_array().map(Vec::as_slice) else {
                continue;
            };
            let is_on_that_chip =
                chip.is_null() || kept_chip.is_none() || chip_name(Some(chip)) == kept_chip;
            if is_same(line, kept_line) && is_on_that_chip {
                let on_chip = if counts_as_true(chip) {
                    format!(" on {}", chip_name(Some(chip)).unwrap_or("None"))
                } else {
                    String::new()
                };
                findings.push(Finding::refusing(
                    "PIN_POWER_FAIL",
                    format!(
                        "the project uses GPIO line {}{on_chip}, which this device keeps as its \
                         power-fail signal (spec/retain.md §5) - map another line, or declare \
                         another pin",
                        as_text(line)
                    ),
                ));
                break;
            }
        }
    }

    // HOW MANY I/O MODULES: a REAL limit or none. A runtime says
    // `io_modules.max` only when something imposes it - an ESP32's two
    // cores exchange one bus device - and absent means no limit.
    let modules_wanted = if_whole(needs.get("io_modules"));
    let modules_carried =
        if_whole(object(target.get("io_modules")).and_then(|io_modules| io_modules.get("max")));
    if let (Some(wanted), Some(carried)) = (modules_wanted, modules_carried) {
        if is_above(wanted, carried) {
            findings.push(Finding::refusing(
                "IO_MODULES_TOO_MANY",
                format!(
                    "the project has {} I/O modules, and this device carries {} - its two cores \
                     exchange one bus device at a time",
                    as_text(wanted),
                    as_text(carried)
                ),
            ));
        }
    }

    // WHAT A LOST MODULE DOES (wasmplc spec/io-loss.md §4): a firmware that
    // does not say io_loss ignores it - the program still runs, so this
    // warns and never refuses.
    let on_loss = members(needs.get("io_loss"));
    if !on_loss.is_empty() && target.get("io_loss") != Some(&Value::Bool(true)) {
        findings.push(Finding::advisory(
            "IO_LOSS_IGNORED",
            format!(
                "this firmware ignores what the project says a lost I/O module does ({}) - \
                 update the firmware for it to apply",
                joined(&on_loss)
            ),
        ));
    }

    findings.extend(check_pwm(target.get("pwm"), needs.get("pwm")));
    findings.extend(check_analog(target.get("analog"), needs.get("analog")));
    findings.extend(check_rgb(target.get("rgb"), needs.get("rgb")));

    // THE SIZES. `null` is no limit, which is why these are two checks
    // and not a comparison against a default: a large number standing in
    // for "no limit" is a limit the day someone passes it.
    for (need_key, limit_key, label) in [
        ("pi_bytes", "pi_max_bytes", "process image"),
        ("program_bytes", "program_bytes_max", "program"),
    ] {
        let (Some(size), Some(limit)) = (said(needs.get(need_key)), said(target.get(limit_key)))
        else {
            continue;
        };
        if is_above(size, limit) {
            findings.push(Finding::refusing(
                format!("{}_TOO_LARGE", need_key.to_uppercase()),
                format!(
                    "the {label} is {} bytes, over the target's {}",
                    as_text(size),
                    as_text(limit)
                ),
            ));
        }
    }

    // Blocking first, each kind as it was found.
    findings.sort_by_key(|finding| !finding.blocking);
    findings
}

/// A table of lines by number, as a descriptor's `pwm.lines` is once
/// read: a key of digits is the number, and of two that are one number
/// the later is kept. JSON has only text for a key; the line a project
/// names is a number.
fn lines_by_number(table: &Map<String, Value>) -> Vec<(Value, &Value)> {
    let mut lines: Vec<(Value, &Value)> = Vec::new();
    for (key, channel) in table {
        let is_digits = !key.is_empty() && key.bytes().all(|byte| byte.is_ascii_digit());
        let line = match key.parse::<u64>() {
            Ok(number) if is_digits => json!(number),
            _ => json!(key),
        };
        match lines.iter_mut().find(|(other, _)| *other == line) {
            Some(known) => known.1 = channel,
            None => lines.push((line, channel)),
        }
    }
    lines
}

/// PWM outputs (wasmplc spec/pwm.md) against what the target can make:
/// which lines, how many channels, how many different frequencies, which
/// range. Every refusal names the lines, because "too many PWM outputs" is
/// a puzzle and "GPIO 18 and GPIO 12 are one channel" is an answer.
///
/// `wanted` is `[{line, freq_hz, device?, channel?}, ...]`.
pub fn check_pwm(made: Option<&Value>, wanted: Option<&Value>) -> Vec<Finding> {
    // What names no line is no PWM output.
    let wanted: Vec<&Map<String, Value>> = listed(wanted)
        .iter()
        .filter_map(Value::as_object)
        .filter(|output| output.contains_key("line"))
        .collect();
    if wanted.is_empty() {
        return Vec::new();
    }
    let lines_of = |outputs: &[&Map<String, Value>]| {
        lines_named(
            outputs
                .iter()
                .map(|output| output["line"].clone())
                .collect(),
        )
    };
    let all_lines = lines_of(&wanted);
    let Some(Value::Object(made)) = made else {
        return vec![Finding::advisory(
            "PWM_UNKNOWN",
            format!(
                "the target does not say what PWM it can make, so {all_lines} cannot be checked"
            ),
        )];
    };

    // A LINUX DEVICE says which PWM controllers its kernel exposes, not
    // what they can do - the board's descriptor says that, when a project
    // is built. What only the device knows is whether its overlay is on.
    if let (false, Some(Value::Array(exposed))) =
        (made.contains_key("channels"), made.get("controllers"))
    {
        let not_exposed: Vec<&Map<String, Value>> = wanted
            .iter()
            .filter(|output| {
                said_true(output.get("device")).is_some_and(|device| !is_among(device, exposed))
            })
            .copied()
            .collect();
        let Some(first) = not_exposed.first() else {
            return Vec::new();
        };
        return vec![Finding::refusing(
            "PWM_NOT_ENABLED",
            format!(
                "hardware PWM is not enabled on this device - {} need{} {}, which its kernel \
                 does not expose (on a Raspberry Pi: dtoverlay=pwm-2chan in \
                 /boot/firmware/config.txt, then reboot)",
                lines_of(&not_exposed),
                if not_exposed.len() == 1 { "s" } else { "" },
                as_text_or_none(first.get("device"))
            ),
        )];
    }
    let Some(channels) = said_true(made.get("channels")) else {
        return vec![Finding::refusing(
            "PWM_UNSUPPORTED",
            format!("the target has no hardware PWM; the project drives {all_lines} as PWM"),
        )];
    };

    let mut findings: Vec<Finding> = Vec::new();
    // Line to channel; no table is any GPIO line.
    let channel_of_line = object(made.get("lines")).map(lines_by_number);
    let this_device = said_true(made.get("device"));
    let mut lines_of_channel: Vec<(&Value, Vec<&Value>)> = Vec::new();
    for output in &wanted {
        let line = &output["line"];
        let Some(channel_of_line) = &channel_of_line else {
            continue;
        };
        let Some((_, channel)) = channel_of_line
            .iter()
            .find(|(known, _)| is_same(known, line))
        else {
            let pwm_lines = channel_of_line
                .iter()
                .map(|(line, _)| line.clone())
                .collect();
            findings.push(Finding::refusing(
                "PWM_LINE",
                format!(
                    "GPIO {} has no hardware PWM on this target (PWM lines: {})",
                    as_text(line),
                    lines_named(pwm_lines)
                ),
            ));
            continue;
        };
        match lines_of_channel
            .iter_mut()
            .find(|(known, _)| is_same(known, channel))
        {
            Some((_, lines)) => lines.push(line),
            None => lines_of_channel.push((channel, vec![line])),
        }
        if let (Some(this_device), Some(named_device)) =
            (this_device, said_true(output.get("device")))
        {
            let named_channel = output.get("channel").unwrap_or(&Value::Null);
            if !is_same(named_device, this_device) || !is_same(named_channel, channel) {
                findings.push(Finding::refusing(
                    "PWM_DEVICE",
                    format!(
                        "GPIO {} is PWM channel {} of {} here, but the project names channel {} \
                         of {} - pick the pin again in the I/O map",
                        as_text(line),
                        as_text(channel),
                        as_text(this_device),
                        as_text(named_channel),
                        as_text(named_device)
                    ),
                ));
            }
        }
    }
    lines_of_channel.sort_by(|(left, _), (right, _)| in_some_order(left, right));
    for (channel, lines) in &lines_of_channel {
        if lines.len() > 1 {
            let named: Vec<String> = lines
                .iter()
                .map(|line| format!("GPIO {}", as_text(line)))
                .collect();
            findings.push(Finding::refusing(
                "PWM_SHARED_CHANNEL",
                format!(
                    "{} are the same PWM channel ({}) - only one of them can be PWM",
                    named.join(" and "),
                    as_text(channel)
                ),
            ));
        }
    }
    if is_above(&json!(wanted.len()), channels) {
        findings.push(Finding::refusing(
            "PWM_TOO_MANY",
            format!(
                "the target has {} PWM channels; the project uses {} ({all_lines})",
                as_text(channels),
                wanted.len()
            ),
        ));
    }

    // An output that names no frequency has none to be held to.
    let with_frequency: Vec<(&Map<String, Value>, &Value)> = wanted
        .iter()
        .filter_map(|output| Some((*output, output.get("freq_hz")?)))
        .collect();
    let frequencies = in_order(distinct(
        with_frequency
            .iter()
            .map(|(_, frequency)| (*frequency).clone())
            .collect(),
    ));
    if let Some(at_once) = if_whole(made.get("frequencies")) {
        if is_above(&json!(frequencies.len()), at_once) {
            let named: Vec<String> = frequencies
                .iter()
                .map(|frequency| format!("{} Hz", as_text(frequency)))
                .collect();
            findings.push(Finding::refusing(
                "PWM_FREQUENCIES",
                format!(
                    "the target can run {} different PWM frequencies at once; the project uses \
                     {} ({})",
                    as_text(at_once),
                    frequencies.len(),
                    named.join(", ")
                ),
            ));
        }
    }
    let (lowest, highest) = (made.get("min_hz"), made.get("max_hz"));
    for (output, frequency) in &with_frequency {
        let is_too_low = if_whole(lowest).is_some_and(|lowest| is_below(frequency, lowest));
        let is_too_high = if_whole(highest).is_some_and(|highest| is_above(frequency, highest));
        if is_too_low || is_too_high {
            findings.push(Finding::refusing(
                "PWM_FREQ_RANGE",
                format!(
                    "GPIO {} at {} Hz is outside what the target can make ({} to {} Hz)",
                    as_text(&output["line"]),
                    as_text(frequency),
                    as_text_or_none(lowest),
                    as_text_or_none(highest)
                ),
            ));
        }
    }
    if let Some(exact_below) = if_whole(made.get("exact_below_hz")) {
        let rounded: Vec<&Map<String, Value>> = with_frequency
            .iter()
            .filter(|(_, frequency)| is_above(frequency, exact_below))
            .map(|(output, _)| *output)
            .collect();
        if !rounded.is_empty() {
            findings.push(Finding::advisory(
                "PWM_RESOLUTION",
                format!(
                    "above {} Hz this target cannot place every step of the 0-10000 duty scale, \
                     so the duty of {} is rounded",
                    as_text(exact_below),
                    lines_of(&rounded)
                ),
            ));
        }
    }
    findings
}

/// Analog inputs (wasmplc spec/analog.md) against the lines the target can
/// read: none at all (a Raspberry Pi has no ADC), or not that line.
pub fn check_analog(read: Option<&Value>, wanted: Option<&Value>) -> Vec<Finding> {
    let wanted = members(wanted);
    if wanted.is_empty() {
        return Vec::new();
    }
    let all_lines = lines_named(wanted.clone());
    let Some(Value::Object(read)) = read else {
        return vec![Finding::advisory(
            "ANALOG_UNKNOWN",
            format!(
                "the target does not say which lines can read analog, so {all_lines} cannot be \
                 checked"
            ),
        )];
    };
    let analog_lines = members(read.get("lines"));
    if analog_lines.is_empty() {
        return vec![Finding::refusing(
            "ANALOG_UNSUPPORTED",
            format!("the target has no analog inputs; the project reads {all_lines} as analog"),
        )];
    }
    let not_analog: Vec<Value> = wanted
        .into_iter()
        .filter(|line| !is_among(line, &analog_lines))
        .collect();
    if not_analog.is_empty() {
        return Vec::new();
    }
    vec![Finding::refusing(
        "ANALOG_LINE",
        format!(
            "{} cannot read analog on this target (analog lines: {})",
            lines_named(not_analog),
            lines_named(analog_lines)
        ),
    )]
}

/// RGB LEDs (wasmplc spec/rgb.md) against how many the target can drive at
/// once - on any GPIO line, so a count and not a list of lines.
pub fn check_rgb(driven: Option<&Value>, wanted: Option<&Value>) -> Vec<Finding> {
    let wanted = members(wanted);
    if wanted.is_empty() {
        return Vec::new();
    }
    let all_lines = lines_named(wanted.clone());
    let Some(channels) = if_whole(object(driven).and_then(|driven| driven.get("channels"))) else {
        return vec![Finding::advisory(
            "RGB_UNKNOWN",
            format!(
                "the target does not say whether it can drive RGB LEDs, so {all_lines} cannot \
                 be checked"
            ),
        )];
    };
    if whole_number(channels) == Some(0) {
        return vec![Finding::refusing(
            "RGB_UNSUPPORTED",
            format!("the target cannot drive RGB LEDs; the project has one on {all_lines}"),
        )];
    }
    if is_above(&json!(wanted.len()), channels) {
        return vec![Finding::refusing(
            "RGB_TOO_MANY",
            format!(
                "the project has {} RGB LEDs ({all_lines}), and this target drives at most {}",
                wanted.len(),
                as_text(channels)
            ),
        )];
    }
    Vec::new()
}

// ---- what a built module maps (its `wasmplc.io`) --------------------------------

/// The gpio entries of a module's `wasmplc.io` (wasmplc-core spec/abi.md
/// §5b).
fn gpio_entries(entries: &Value) -> impl Iterator<Item = &Map<String, Value>> {
    listed(Some(entries))
        .iter()
        .filter_map(Value::as_object)
        .filter(|entry| entry.get("kind").and_then(Value::as_str) == Some("gpio"))
}

/// The lines an entry lists under `key`, each an object with a whole
/// number for its `line`.
fn lines_listed<'a>(
    entry: &'a Map<String, Value>,
    key: &str,
) -> impl Iterator<Item = &'a Value> + use<'a> {
    listed(entry.get(key))
        .iter()
        .filter_map(|listed| if_whole(listed.as_object()?.get("line")))
}

/// The GPIO lines a module's `wasmplc.io` entries drive or read: `[chip,
/// line]` for every line of every gpio entry, the chip `null` when the
/// entry does not say.
pub fn gpio_lines_of_io(entries: &Value) -> Vec<Value> {
    let mut lines: Vec<Value> = Vec::new();
    for entry in gpio_entries(entries) {
        let chip = object(entry.get("bus_params"))
            .and_then(|params| params.get("chip"))
            .filter(|chip| chip.is_string());
        for run in ["inputs", "outputs"] {
            let run = object(entry.get(run)).and_then(|run| run.get("lines"));
            for line in listed(run)
                .iter()
                .filter(|line| whole_number(line).is_some())
            {
                lines.push(json!([chip, line]));
            }
        }
        for key in ["pwm", "analog", "rgb"] {
            for line in lines_listed(entry, key) {
                lines.push(json!([chip, line]));
            }
        }
    }
    lines
}

/// One PWM output as `check` takes it, or None when the line or the
/// frequency is no whole number. The device and its channel only when a
/// device is named.
fn pwm_need(
    line: Option<&Value>,
    frequency: Option<&Value>,
    device: Option<&Value>,
    channel: Option<&Value>,
) -> Option<Value> {
    let mut need = Map::new();
    need.insert("line".to_owned(), if_whole(line)?.clone());
    need.insert("freq_hz".to_owned(), if_whole(frequency)?.clone());
    if let Some(device) = device.filter(|device| device.as_str().is_some_and(|d| !d.is_empty())) {
        need.insert("device".to_owned(), device.clone());
        need.insert("channel".to_owned(), json!(channel));
    }
    Some(Value::Object(need))
}

/// A module's PWM lines, from its `wasmplc.io`.
pub fn pwm_of_io(entries: &Value) -> Vec<Value> {
    let mut outputs: Vec<Value> = Vec::new();
    for entry in gpio_entries(entries) {
        for output in listed(entry.get("pwm")).iter().filter_map(Value::as_object) {
            outputs.extend(pwm_need(
                output.get("line"),
                output.get("freq_hz"),
                output.get("pwm_device"),
                output.get("pwm_channel"),
            ));
        }
    }
    outputs
}

/// A module's analog input lines, from its `wasmplc.io`.
pub fn analog_of_io(entries: &Value) -> Vec<Value> {
    gpio_entries(entries)
        .flat_map(|entry| lines_listed(entry, "analog"))
        .cloned()
        .collect()
}

/// A module's RGB LED lines, from its `wasmplc.io`.
pub fn rgb_of_io(entries: &Value) -> Vec<Value> {
    gpio_entries(entries)
        .flat_map(|entry| lines_listed(entry, "rgb"))
        .cloned()
        .collect()
}

// ---- what a controller says over its console ------------------------------------

/// Fields of a `WASMPLC OK caps` line that are integers, not strings.
const CAPS_INTS: [&str; 15] = [
    "pi_max_bytes",
    "program_bytes_max",
    "program_memory_bytes_max",
    "artifact.aot_format",
    "retain.period_s",
    "retain.holdup_ms",
    "retain.power_fail_line",
    "pwm.channels",
    "pwm.frequencies",
    "pwm.min_hz",
    "pwm.max_hz",
    "pwm.exact_below_hz",
    "analog.max_mv",
    "rgb.channels",
    "io_modules.max",
];

/// ...and the ones that are lists of integers - line numbers.
const CAPS_INT_LISTS: [&str; 1] = ["analog.lines"];

/// ...and the ones that are flags. A console line carries text, so a
/// firmware saying `debug.breakpoints=0` would otherwise transcribe to the
/// string "0" - which is truthy, and would advertise a surface the board
/// does not have. The edge compares these against `false`, so the type is
/// load-bearing rather than cosmetic.
///
/// A value that is neither spelling passes through as a string, like every
/// other unrecognised field: this transcribes, it does not judge.
/// `retain.warm` (2026-10-22): `WASMPLC ACTIVATE` takes `warm` and carries
/// retained values across the restart. `retain.exact_reset` (2026-10-22):
/// a reset that is not a power-on brings the retained values back exactly,
/// from RAM. `retain.map` (2026-11-28): it takes `WASMPLC RETAIN MAP`, the
/// copy list that carries retained values onto a changed layout.
/// `io_loss` (2026-12-14): it acts on a module's health,
/// clear_invalid_inputs and fault_on_loss - read as a flag by the deploy
/// warning (wasmplc/spec/io-loss.md §4).
const CAPS_BOOLS: [&str; 6] = [
    "debug.single_cycle",
    "debug.breakpoints",
    "retain.warm",
    "retain.exact_reset",
    "retain.map",
    "io_loss",
];

/// Fields whose value is a comma-separated LIST on the console line.
///
/// `io_modules.*` joined `buses` here on 2026-09-08, when those three
/// stopped being booleans. A boolean said "this device can scan" and meant
/// "on its i2c buses" - the bus kind was implicit, so a Workbench put a
/// scan button on a CAN row and the runtime refused it. The value is the
/// bus kinds each helper is implemented for, which is the fact that was
/// missing, and an empty list degrades exactly as `false` did.
const CAPS_LISTS: [&str; 5] = [
    "buses",
    "io_modules.monitor",
    "io_modules.discover",
    "pwm.controllers",
    "io_modules.prove_safe_state",
];
const CAPS_TRUE: [&str; 4] = ["1", "true", "yes", "on"];
const CAPS_FALSE: [&str; 4] = ["0", "false", "no", "off"];

/// ...and the ones that are not `capabilities` at all: the hardware a
/// device is (`platform=`) belongs in `/info.platform`, with `board=` the
/// build's own name for it; the controller type it was built as
/// (`controller=`) in `/info.controller`. Both are composed
/// `<manufacturer>.<id>` catalog ids, as the firmware says them.
const CAPS_PLATFORM: [(&str, &str); 2] = [("platform", "id"), ("board", "build")];
const CAPS_CONTROLLER: [(&str, &str); 1] = [("controller", "id")];

/// ...and WHICH SOFTWARE, which is `/info.runtime` and `/info.versions`
/// rather than a capability (2026-10-03): the kind (`zephyr`, `esp-idf`,
/// `linux`), the OS version under it, and the commit the firmware was
/// built from.
const CAPS_INFO_TOP: [&str; 1] = ["runtime"];
const CAPS_INFO_NESTED: [&str; 1] = ["versions"];

/// What `from_console_line` raised in Python: a line that is no caps line
/// (`ValueError`), or a dotted field under a name the line already gave a
/// plain value (`TypeError`, from `caps.setdefault(head, {})[tail] = ...`).
#[derive(Debug, Clone, PartialEq)]
pub struct CapsLineError(pub String);

impl std::fmt::Display for CapsLineError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for CapsLineError {}

/// What Python's `str.isspace` takes for space: Unicode's, and the four
/// separators of ASCII (file, group, record, unit) with it.
fn is_python_space(character: char) -> bool {
    character.is_whitespace() || matches!(character, '\x1c'..='\x1f')
}

/// Python's `int(text)`: space around it, a sign, decimal digits with one
/// `_` allowed between two of them. None where Python raises ValueError -
/// and, unlike Python, for a number past 64 bits (JSON here holds none).
pub fn python_int_of_text(text: &str) -> Option<i64> {
    let text = text.trim_matches(is_python_space);
    let (negative, digits) = match text.as_bytes().first() {
        Some(b'-') => (true, &text[1..]),
        Some(b'+') => (false, &text[1..]),
        _ => (false, text),
    };
    if digits.is_empty()
        || digits.starts_with('_')
        || digits.ends_with('_')
        || digits.contains("__")
        || !digits.chars().all(|c| c.is_ascii_digit() || c == '_')
    {
        return None;
    }
    let magnitude: i128 = digits.replace('_', "").parse().ok()?;
    i64::try_from(if negative { -magnitude } else { magnitude }).ok()
}

/// The Python type name a value has, as its TypeError messages say it.
fn python_type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "NoneType",
        Value::Bool(_) => "bool",
        Value::Number(number) if number.is_i64() || number.is_u64() => "int",
        Value::Number(_) => "float",
        Value::String(_) => "str",
        Value::Array(_) => "list",
        Value::Object(_) => "dict",
    }
}

/// Transcribe a controller's `WASMPLC OK caps ...` into `{platform,
/// controller, capabilities, runtime, versions}` - the same objects a Linux
/// tier serves over HTTP. `controller` is null, `runtime` null and
/// `versions` empty when the line does not say.
///
/// Transcription, not translation, and that is the whole design: the
/// controller emits `/info`'s field names, so this splits on `=`, nests on
/// `.`, and invents nothing. A field this does not recognise is passed
/// through as a string rather than dropped, so a firmware that learns to
/// say something new is not silenced by an older engineering server.
///
/// `label` is deliberately absent from both: a device reports catalog ids,
/// and the human labels live in those descriptors, which the engineering
/// server already reads. A label made up here would be a second source for
/// the same string.
pub fn from_console_line(line: &str) -> Result<Value, CapsLineError> {
    if !line.starts_with("WASMPLC OK caps") {
        return Err(CapsLineError(format!(
            "not a caps line: {}",
            str_repr(line)
        )));
    }
    let mut caps = Map::new();
    let mut platform = Map::new();
    platform.insert("source".to_owned(), json!("firmware"));
    let mut controller = Value::Null;
    let mut runtime = Value::Null;
    let mut versions = Map::new();
    for part in line.split(is_python_space).filter(|part| !part.is_empty()) {
        let Some((key, value)) = part.split_once('=') else {
            continue;
        };
        // A space in a value is `%20` and a `%` is `%25` on the link
        // (wasmplc-core/spec/link-vocabulary.txt) - the rule is restated
        // here, not changed.
        let value = value.replace("%20", " ").replace("%25", "%");
        if let Some((_, field)) = CAPS_PLATFORM.iter().find(|(name, _)| *name == key) {
            platform.insert((*field).to_owned(), json!(value));
            continue;
        }
        if let Some((_, field)) = CAPS_CONTROLLER.iter().find(|(name, _)| *name == key) {
            controller = json!({*field: value, "source": "firmware"});
            continue;
        }
        if CAPS_INFO_TOP.contains(&key) {
            runtime = json!(value);
            continue;
        }
        let dotted = key.split_once('.');
        if let Some((head, tail)) = dotted {
            if CAPS_INFO_NESTED.contains(&head) {
                versions.insert(tail.to_owned(), json!(value));
                continue;
            }
        }
        let parsed = if CAPS_INTS.contains(&key) {
            if value == "null" {
                // UNBOUNDED, not zero. A controller's ceiling is a flash
                // slot and always a number; a Linux runtime reads a module
                // from disk and has none - the one case an int field is
                // allowed to say so on a wire that otherwise has no way to
                // spell None (the Linux comm engine's `caps_line`).
                Value::Null
            } else {
                python_int_of_text(&value).map_or_else(|| json!(value), |number| json!(number))
            }
        } else if CAPS_BOOLS.contains(&key) {
            let low = value.to_lowercase();
            if CAPS_TRUE.contains(&low.as_str()) {
                json!(true)
            } else if CAPS_FALSE.contains(&low.as_str()) {
                json!(false)
            } else {
                json!(value)
            }
        } else if CAPS_LISTS.contains(&key) {
            json!(value
                .split(',')
                .filter(|item| !item.is_empty())
                .collect::<Vec<_>>())
        } else if CAPS_INT_LISTS.contains(&key) {
            // `b.strip().isdigit()`, then `int(b)`: ASCII digits only here
            // (Python's isdigit also takes other scripts' digits).
            let numbers: Vec<Value> = value
                .split(',')
                .map(|item| item.trim_matches(is_python_space))
                .filter(|item| !item.is_empty() && item.bytes().all(|b| b.is_ascii_digit()))
                .filter_map(|item| item.parse::<u64>().ok())
                .map(|number| json!(number))
                .collect();
            Value::Array(numbers)
        } else {
            json!(value)
        };
        match dotted {
            Some((head, tail)) => {
                let group = caps
                    .entry(head.to_owned())
                    .or_insert_with(|| Value::Object(Map::new()));
                let Value::Object(group) = group else {
                    // Python: `"3"["channels"] = ...` raised.
                    return Err(CapsLineError(match group {
                        Value::Array(_) => {
                            "list indices must be integers or slices, not str".to_owned()
                        }
                        other => format!(
                            "'{}' object does not support item assignment",
                            python_type_name(other)
                        ),
                    }));
                };
                group.insert(tail.to_owned(), parsed);
            }
            None => {
                caps.insert(key.to_owned(), parsed);
            }
        }
    }
    Ok(json!({
        "platform": platform,
        "controller": controller,
        "capabilities": caps,
        "runtime": runtime,
        "versions": versions,
    }))
}

// ---- what a controller's descriptor answers ------------------------------------

/// A descriptor whose gpio bus names its pins (`pins`, `pin_prefix`),
/// with the line numbers it does not write put back - `lines`,
/// `pwm.lines`, `analog.lines`, `claims.gpio_lines` - as the toolchain's
/// `wasmplc_capabilities.expand_pins` puts them back for a descriptor read
/// without the server. A pin with a port is its place in the list (PI1,
/// the STM32F746G Discovery's LED, is 19), one with none its number alone
/// (GPIO17 is 17); its name is the prefix, the port and the pin. A copy;
/// a name that is no pin is left out.
///
/// `descriptors::with_line_numbers` is the server's own reading of the
/// same pins, which also says what is wrong with them for a save to
/// refuse; this one says nothing and is what `controller_capabilities`
/// rests on.
pub fn expand_pins(descriptor: &Map<String, Value>) -> Map<String, Value> {
    let mut document = descriptor.clone();
    let Some(Value::Array(buses)) = document.get_mut("buses") else {
        return document;
    };
    // Every pin of every gpio bus, by name: another bus claims pins by it.
    let mut line_of_any_pin = Map::new();
    for bus in buses.iter_mut() {
        let Some(bus) = bus.as_object_mut() else {
            continue;
        };
        let is_gpio = bus.get("kind").and_then(Value::as_str) == Some("gpio");
        let (true, Some(Value::Array(pins))) = (is_gpio, bus.get("pins")) else {
            continue;
        };
        let prefix = said_true(bus.get("pin_prefix")).map_or_else(|| "GPIO".to_owned(), as_text);
        let mut line_of_pin = Map::new();
        for (place, pin) in pins.iter().enumerate() {
            let Some(number) = if_whole(pin.as_object().and_then(|pin| pin.get("pin"))) else {
                continue;
            };
            match said_true(pin.get("port")) {
                None => line_of_pin.insert(format!("{prefix}{}", as_text(number)), number.clone()),
                Some(Value::String(port)) => line_of_pin.insert(
                    format!("{prefix}{}{}", port.to_uppercase(), as_text(number)),
                    json!(place),
                ),
                // A port that is no text names no pin (Python raised).
                Some(_) => continue,
            };
        }
        bus.insert(
            "lines".to_owned(),
            Value::Array(line_of_pin.values().cloned().collect()),
        );
        if let Some(Value::Object(pwm)) = bus.get_mut("pwm") {
            if let Some(Value::Object(channel_of_pin)) = pwm.get("pins") {
                let mut channel_of_line = Map::new();
                for (pin, channel) in channel_of_pin {
                    if let Some(line) = line_of_pin.get(pin) {
                        channel_of_line.insert(as_text(line), channel.clone());
                    }
                }
                pwm.insert("lines".to_owned(), Value::Object(channel_of_line));
            }
        }
        if let Some(Value::Object(analog)) = bus.get_mut("analog") {
            if let Some(Value::Array(analog_pins)) = analog.get("pins") {
                let lines = lines_of_pins(analog_pins, &line_of_pin);
                analog.insert("lines".to_owned(), lines);
            }
        }
        line_of_any_pin.extend(line_of_pin);
    }
    for bus in buses.iter_mut() {
        if let Some(Value::Object(claims)) = bus.get_mut("claims") {
            if let Some(Value::Array(claimed_pins)) = claims.get("pins") {
                let lines = lines_of_pins(claimed_pins, &line_of_any_pin);
                claims.insert("gpio_lines".to_owned(), lines);
            }
        }
    }
    document
}

/// The lines of the pins named, those that are pins.
fn lines_of_pins(names: &[Value], line_of_pin: &Map<String, Value>) -> Value {
    names
        .iter()
        .filter_map(|name| line_of_pin.get(name.as_str()?))
        .cloned()
        .collect()
}

/// The part of `capabilities` a controller's DESCRIPTOR can answer - the
/// descriptor already on its platform and its base.
///
/// A descriptor describes a board; a device's own report describes the
/// firmware flashed onto one. They overlap on `buses`, a soldered
/// power-fail pin (`retain`) and the PWM, analog and RGB a board's pins
/// offer, and nowhere else: buses are a firmware decision on a
/// controller, so two boards of one descriptor can carry different
/// images. This answers only what it honestly knows; everything else
/// goes unchecked, to be asked of the device at deploy.
///
/// What it buys is the check that needs no device: a project using i2c
/// whose controller has no i2c bus is wrong the moment it is built.
pub fn controller_capabilities(descriptor: &Map<String, Value>) -> Map<String, Value> {
    let descriptor = expand_pins(descriptor);
    let mut capabilities = Map::new();
    let Some(Value::Array(buses)) = descriptor.get("buses") else {
        return capabilities;
    };
    let buses: Vec<&Map<String, Value>> = buses.iter().filter_map(Value::as_object).collect();
    let kinds = buses
        .iter()
        .filter_map(|bus| said_true(bus.get("kind")))
        .cloned()
        .collect();
    capabilities.insert("buses".to_owned(), json!(in_order(distinct(kinds))));

    let gpio_buses: Vec<&Map<String, Value>> = buses
        .iter()
        .filter(|bus| bus.get("kind").and_then(Value::as_str) == Some("gpio"))
        .copied()
        .collect();
    let of_first_gpio_bus = |key: &str| object(gpio_buses.first().and_then(|bus| bus.get(key)));

    // THE POWER-FAIL PIN SOLDERED ON THE BOARD (wasmplc spec/retain.md §2),
    // in the shape a device reports its own, so `check` refuses a project
    // that maps it with no device in reach. The board's gpio chip is its
    // one gpio bus's - `soc` on an ESP32.
    let power_fail =
        object(object(descriptor.get("retain")).and_then(|retain| retain.get("power_fail")));
    if let Some((power_fail, pin)) =
        power_fail.and_then(|power_fail| Some((power_fail, if_whole(power_fail.get("pin"))?)))
    {
        let chip = match gpio_buses.as_slice() {
            [only] => object(only.get("default_params")).and_then(|params| params.get("chip")),
            _ => None,
        };
        capabilities.insert(
            "retain".to_owned(),
            json!({
                "power_fail": "declared",
                "power_fail_line": pin,
                "power_fail_chip": chip,
                "holdup_ms": said_true(power_fail.get("holdup_ms")).unwrap_or(&json!(0)),
            }),
        );
    }

    // HARDWARE PWM (wasmplc spec/pwm.md): the gpio bus's `pwm` table. No
    // table is "not known" - the Pi 5 has PWM nobody has tested yet - and
    // only `channels: 0` says a board has none.
    if let Some(table) =
        of_first_gpio_bus("pwm").filter(|table| if_whole(table.get("channels")).is_some())
    {
        let mut pwm = Map::new();
        for key in [
            "channels",
            "frequencies",
            "min_hz",
            "max_hz",
            "exact_below_hz",
            "device",
            "enable",
        ] {
            if let Some(value) = table.get(key) {
                pwm.insert(key.to_owned(), value.clone());
            }
        }
        if let Some(Value::Object(channel_of_line)) = table.get("lines") {
            // A key is a line's number as text; 007 is line 7.
            let mut lines = Map::new();
            for (line, channel) in channel_of_line {
                let is_digits = !line.is_empty() && line.bytes().all(|byte| byte.is_ascii_digit());
                if is_digits && whole_number(channel).is_some() {
                    let without_zeros = line.trim_start_matches('0');
                    let number = if without_zeros.is_empty() {
                        "0"
                    } else {
                        without_zeros
                    };
                    lines.insert(number.to_owned(), channel.clone());
                }
            }
            pwm.insert("lines".to_owned(), Value::Object(lines));
        }
        capabilities.insert("pwm".to_owned(), Value::Object(pwm));
    }

    // ANALOG INPUTS (wasmplc spec/analog.md): the lines the board can read
    // as analog. `lines: []` is "none" - a Pi has no ADC - and no table is
    // "not known".
    if let Some((table, Value::Array(lines))) =
        of_first_gpio_bus("analog").and_then(|table| Some((table, table.get("lines")?)))
    {
        let mut analog = Map::new();
        let lines: Vec<&Value> = lines
            .iter()
            .filter(|line| whole_number(line).is_some())
            .collect();
        analog.insert("lines".to_owned(), json!(lines));
        if let Some(most) = if_whole(table.get("max_mv")) {
            analog.insert("max_mv".to_owned(), most.clone());
        }
        capabilities.insert("analog".to_owned(), Value::Object(analog));
    }

    // RGB LEDS (wasmplc spec/rgb.md): how many addressable LEDs the board
    // drives at once, on any of its gpio lines. `channels: 0` is none; no
    // table is "not known".
    if let Some(channels) =
        of_first_gpio_bus("rgb").and_then(|table| if_whole(table.get("channels")))
    {
        capabilities.insert("rgb".to_owned(), json!({"channels": channels}));
    }
    capabilities
}

// ---- what a project needs --------------------------------------------------------

/// The number a channel's name ends in (`GPIO17` is 17), as the line it
/// is. None for a name that ends in no digit, and for a number past any
/// line there is.
fn line_of_channel(channel: Option<&Value>) -> Option<u64> {
    let name = said_true(channel).map(as_text).unwrap_or_default();
    // Python's `$` is also the place before a last line break.
    let name = name.strip_suffix('\n').unwrap_or(&name);
    let without_digits = name.trim_end_matches(|letter: char| letter.is_ascii_digit());
    name.get(without_digits.len()..)?.parse().ok()
}

/// What a built project requires of whatever runs it, from the one source
/// that knows: its `io_map.json` (wasmplc-core spec/abi.md §5b), as a page
/// holds it - which may be one somebody is in the middle of editing, so a
/// question about it does not fail where the build would explain.
///
/// `buses`, how many I/O modules, the GPIO lines it maps (`gpio_lines`,
/// `pwm`, `analog`, `rgb`, as `check` takes them) and what it says a lost
/// module does. The sizes are left out, not guessed: the process image's
/// size is the generated manifest's to say.
pub fn project_needs(io_map: Option<&Value>) -> Map<String, Value> {
    let mut needs = Map::new();
    let Some(Value::Object(io_map)) = io_map else {
        return needs;
    };
    // A list of `{name, kind, params}` in the file, an object keyed by
    // name as some pages hold it. Of two buses of one name the later is
    // the bus.
    let mut buses: Vec<(Value, &Value)> = Vec::new();
    match io_map.get("buses") {
        Some(Value::Array(in_the_file)) => {
            for bus in in_the_file.iter().filter(|bus| bus.is_object()) {
                let name = bus.get("name").cloned().unwrap_or(Value::Null);
                match buses.iter_mut().find(|(known, _)| is_same(known, &name)) {
                    Some(known) => known.1 = bus,
                    None => buses.push((name, bus)),
                }
            }
        }
        Some(Value::Object(by_name)) => {
            buses.extend(by_name.iter().map(|(name, bus)| (json!(name), bus)));
        }
        Some(other) if counts_as_true(other) => return needs,
        _ => {}
    }
    // The bus a channel says owns it; no owner is the bus with no name.
    let bus_of = |channel: &Map<String, Value>| {
        let owner = channel.get("owner").unwrap_or(&Value::Null);
        buses
            .iter()
            .find(|(name, _)| is_same(name, owner))
            .map(|(_, bus)| *bus)
    };

    let mut kinds: Vec<&str> = buses
        .iter()
        .filter_map(|(_, bus)| bus.as_object()?.get("kind")?.as_str())
        .filter(|kind| !kind.is_empty())
        .collect();
    kinds.sort_unstable();
    kinds.dedup();
    if !kinds.is_empty() {
        needs.insert("buses".to_owned(), json!(kinds));
    }

    // I/O modules - devices on a bus, a list in the file and an object
    // keyed by name as a page holds it - against a device's
    // `io_modules.max`.
    let modules: Vec<&Value> = match io_map.get("io_modules") {
        Some(Value::Array(modules)) => modules.iter().collect(),
        Some(Value::Object(modules)) => modules.values().collect(),
        _ => Vec::new(),
    };
    if !modules.is_empty() {
        needs.insert("io_modules".to_owned(), json!(modules.len()));
    }

    let channels: Vec<&Map<String, Value>> = listed(io_map.get("channels"))
        .iter()
        .filter_map(Value::as_object)
        .collect();
    let of_kind = |kind: &'static str| {
        channels
            .iter()
            .filter(move |channel| channel.get("kind").and_then(Value::as_str) == Some(kind))
            .copied()
    };

    let mut gpio_lines: Vec<Value> = Vec::new();
    for channel in &channels {
        let Some(bus) = bus_of(channel).and_then(Value::as_object) else {
            continue;
        };
        if bus.get("kind").and_then(Value::as_str) != Some("gpio") {
            continue;
        }
        if let Some(line) = line_of_channel(channel.get("channel")) {
            let chip = object(bus.get("params"))
                .and_then(|params| params.get("chip"))
                .filter(|chip| chip.is_string());
            gpio_lines.push(json!([chip, line]));
        }
    }
    let mut pwm: Vec<Value> = Vec::new();
    for channel in of_kind("pwm").filter(|channel| bus_of(channel).is_some()) {
        let line = line_of_channel(channel.get("channel")).map(|line| json!(line));
        // The file's flat keys, or a `pwm` object as a page holds them.
        let keys = object(channel.get("pwm")).unwrap_or(channel);
        pwm.extend(pwm_need(
            line.as_ref(),
            keys.get("freq_hz"),
            keys.get("pwm_device"),
            keys.get("pwm_channel"),
        ));
    }
    let lines_of_kind = |kind: &'static str| -> Vec<Value> {
        of_kind(kind)
            .filter(|channel| bus_of(channel).is_some())
            .filter_map(|channel| line_of_channel(channel.get("channel")))
            .map(|line| json!(line))
            .collect()
    };
    let mapped = [
        ("gpio_lines", gpio_lines),
        ("pwm", pwm),
        ("analog", lines_of_kind("analog")),
        ("rgb", lines_of_kind("rgb")),
    ];
    for (key, lines) in mapped {
        if !lines.is_empty() {
            needs.insert(key.to_owned(), Value::Array(lines));
        }
    }

    // What the project says a lost module does, in the words the warning
    // uses (`check`, IO_LOSS_IGNORED).
    let mut on_loss: Vec<&str> = Vec::new();
    if of_kind("health").next().is_some() {
        on_loss.push("comm_ok");
    }
    for (flag, shown_as) in [
        ("clear_invalid_inputs", "Zero inputs"),
        ("fault_on_loss", "Fault when lost"),
    ] {
        if modules
            .iter()
            .any(|module| module.get(flag) == Some(&Value::Bool(true)))
        {
            on_loss.push(shown_as);
        }
    }
    if !on_loss.is_empty() {
        needs.insert("io_loss".to_owned(), json!(on_loss));
    }
    needs
}

/// Which wamrc target serves a runtime that calls itself this arch.
///
/// Two vocabularies, and both are needed: a target NAME says how to
/// invoke wamrc ("esp32s3" carries --xip and a set of intrinsics), an
/// ARCH is what a device answers with. `architecture_of_target` is the
/// toolchain's table from the one to the other; the first target of that
/// arch is the answer.
pub fn aot_target_for(
    artifact: &Map<String, Value>,
    architecture_of_target: &Map<String, Value>,
) -> Option<String> {
    let arch = said_true(artifact.get("arch"))?;
    architecture_of_target
        .iter()
        .find(|(_, architecture)| is_same(architecture, arch))
        .map(|(target, _)| target.clone())
}

// ---- the memory a program takes ----------------------------------------------------

/// WHAT A PROGRAM TAKES FROM WAMR'S POOL beyond its linear memory, at
/// least - measured 2026-12-12 with the pinned WAMR built 32-bit as the
/// ESP-IDF firmware builds it (fast interpreter, a pool allocator, an 8 KB
/// stack), for a 2 KB, a 37 KB and a 68 KB program: the instance and its
/// stack took 10.9-11.0 KB on top of the 64 KB page in every case. A LOWER
/// BOUND, rounded down, so a warning is never given for a program that
/// fits.
pub const MEMORY_BEYOND_LINEAR: u64 = 11_000;

/// ...and what the interpreter adds: its form of the program, 1.17-1.2
/// times the .wasm file's size as measured. Native code runs from the
/// slot and adds 1.3-1.6 KB, inside the figure above.
pub const INTERPRETED_PER_FILE_BYTE: f64 = 1.1;

const WASM_PAGE_BYTES: u64 = 65536;

/// An unsigned LEB128 at `at`: the number and where it ends, or None when
/// the bytes end first. A number past 64 bits is `u64::MAX` (Python's has
/// no end; the vectors say where that shows).
fn unsigned_leb128(bytes: &[u8], at: usize) -> Option<(u64, usize)> {
    let mut number: u64 = 0;
    let mut shift: u32 = 0;
    let mut at = at;
    loop {
        let byte = *bytes.get(at)?;
        at += 1;
        let bits = u64::from(byte & 0x7f);
        // Zeros may go on for as long as they like (`80 80 ... 00`).
        if bits != 0 {
            if shift >= 64 || (bits << shift) >> shift != bits {
                number = u64::MAX;
            } else if number != u64::MAX {
                number |= bits << shift;
            }
        }
        if byte & 0x80 == 0 {
            return Some((number, at));
        }
        shift = shift.saturating_add(7);
    }
}

/// `at` moved on by `length` bytes, at most to the end of what an address
/// holds.
fn moved_on(at: usize, length: u64) -> usize {
    at.saturating_add(usize::try_from(length).unwrap_or(usize::MAX))
}

/// The pages a memory starts with, from its limits at `at`. A 64-bit
/// memory is none of ours: no pages.
fn initial_pages(body: &[u8], at: usize) -> Option<u64> {
    let flags = *body.get(at)?;
    let (pages, _) = unsigned_leb128(body, at.checked_add(1)?)?;
    Some(if flags & 0x04 == 0 { pages } else { 0 })
}

/// The memory an import section brings in, in pages: Some(None) for a
/// section that imports none, None for one that ends before it says.
fn imported_pages(body: &[u8]) -> Option<Option<u64>> {
    let (count, mut at) = unsigned_leb128(body, 0)?;
    // However many it claims, every import takes bytes and those run out.
    for _ in 0..count {
        for _module_then_field in 0..2 {
            let (length, after_length) = unsigned_leb128(body, at)?;
            at = moved_on(after_length, length);
        }
        let kind = *body.get(at)?;
        at += 1;
        match kind {
            // A function: the index of its type.
            0 => at = unsigned_leb128(body, at)?.1,
            // A table: what it holds, then its limits.
            1 => {
                at = at.checked_add(1)?;
                let flags = *body.get(at)?;
                at = unsigned_leb128(body, at + 1)?.1;
                if flags & 1 != 0 {
                    at = unsigned_leb128(body, at)?.1;
                }
            }
            2 => return Some(Some(initial_pages(body, at)?)),
            // A global: its type and whether it changes.
            3 => at = at.checked_add(2)?,
            _ => {}
        }
    }
    Some(None)
}

/// The linear memory a module starts with, from its memory section or the
/// memory it imports: its initial pages, in bytes. None when it is not a
/// module this can read.
pub fn linear_memory_bytes(wasm: &[u8]) -> Option<u64> {
    if wasm.get(..4) != Some(b"\0asm".as_slice()) {
        return None;
    }
    let mut at: usize = 8;
    while let Some(section) = wasm.get(at) {
        let (size, body_at) = unsigned_leb128(wasm, at + 1)?;
        let end = moved_on(body_at, size);
        let body = wasm.get(body_at..end.min(wasm.len())).unwrap_or_default();
        match section {
            5 => {
                let (count, limits_at) = unsigned_leb128(body, 0)?;
                if count == 0 {
                    return Some(0);
                }
                return Some(initial_pages(body, limits_at)?.saturating_mul(WASM_PAGE_BYTES));
            }
            2 => {
                if let Some(pages) = imported_pages(body)? {
                    return Some(pages.saturating_mul(WASM_PAGE_BYTES));
                }
            }
            _ => {}
        }
        at = end;
    }
    Some(0)
}

/// The least a program takes from its runtime's pool while it runs: its
/// linear memory and `MEMORY_BEYOND_LINEAR`, and - interpreted - the
/// interpreter's form of it. None for a module this cannot read.
pub fn program_memory_needs(wasm: &[u8], is_interpreted: bool) -> Option<u64> {
    let mut need = linear_memory_bytes(wasm)?.saturating_add(MEMORY_BEYOND_LINEAR);
    if is_interpreted {
        // Cut off, not rounded, as Python's `int` cuts.
        need = need.saturating_add((wasm.len() as f64 * INTERPRETED_PER_FILE_BYTE) as u64);
    }
    Some(need)
}

/// An ADVISORY finding when a program may not fit the memory its
/// controller says it has (`program_memory_bytes_max`, given as the
/// controller said it), else None. Never blocking (florin, 2026-12-12:
/// "it should not be refused, the user must be warned that it could not
/// fit"): the estimate is a lower bound, and the board has the last word
/// when it loads the program.
///
/// A limit that is no number - a CAPS line may say anything - is no limit
/// to warn about.
pub fn memory_warning(wasm: &[u8], is_interpreted: bool, limit: Option<&Value>) -> Option<Finding> {
    let need = program_memory_needs(wasm, is_interpreted)?;
    let limit = said_true(limit).and_then(amount)?;
    if amounts_in_order(&Amount::Whole(need.into()), &limit) != Ordering::Greater {
        return None;
    }
    // Whole KB, rounded down; a limit with a fraction keeps its `.0`, as
    // Python writes the result of dividing one.
    let limit_kb = match limit {
        Amount::Whole(bytes) => bytes.div_euclid(1024).to_string(),
        Amount::Fraction(bytes) => python_repr(&json!((bytes / 1024.0).floor())),
    };
    let (kind, instead) = if is_interpreted {
        (
            "Universal (.wasm)",
            " - as Native (.aot) it would need less",
        )
    } else {
        ("Native (.aot)", "")
    };
    Some(Finding::advisory(
        "PROGRAM_MEMORY_MAY_NOT_FIT",
        format!(
            "the program needs at least {} KB of memory to run as {kind}, and this controller \
             has {limit_kb} KB: it may not start{instead}",
            need / 1024
        ),
    ))
}
