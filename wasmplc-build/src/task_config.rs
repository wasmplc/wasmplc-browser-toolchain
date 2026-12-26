//! task_config - generate the IEC CONFIGURATION/RESOURCE block from the
//! project's structured task model (wasmplc.json `config`,
//! spec/task-config.md); ../task_config.py, function for function.
//!
//! The point of this module: the CONFIGURATION never has to be hand-written
//! in ST. It is the same job the Workbench's old config-edit.ts did by
//! splicing text, but authoritative and correct-by-construction - the
//! fragile matiec-grammar rules are encoded once, here, instead of
//! round-tripped through a regex editor:
//!
//!   * every TASK declaration is emitted before every PROGRAM ... WITH line
//!     (matiec rejects interleaving: "invalid program configuration in
//!     resource declaration");
//!   * a single RESOURCE (v0 scope, wasmplc-core/spec/abi.md §3 - matches
//!     matiec_tasks / matiec_retain's own boundary);
//!   * INTERVAL-triggered tasks only.
//!
//! Public API:
//! - [`ConfigError`] (Python's `ConfigError(ValueError)`): a task model that
//!   cannot produce a valid CONFIGURATION; `Display` is the message.
//! - [`generate_configuration`]`(config: &Map<String, Value>) ->
//!   Result<String, ConfigError>` - the CONFIGURATION text.
//!
//! The Python's standalone CLI (`python task_config.py wasmplc.json`) is
//! not ported: nothing runs it, and `wasmplc-build configuration` is the
//! command that prints a project's CONFIGURATION.

use serde_json::{Map, Value};
use wasmplc_modkit::python_text::python_repr;

use crate::wasmplc_capabilities::{counts_as_true, python_equals, python_str};

const RESOURCE_INDENT: &str = "    ";
const ENTRY_INDENT: &str = "        ";

/// A task model that can't produce a valid CONFIGURATION.
///
/// Also where the Python raised a ValueError or TypeError of `int()` on a
/// field that is no whole number (an `interval_us` of `"abc"`): the build
/// caught only ConfigError, so those ended the build with a traceback;
/// here they are a ConfigError with `int()`'s own message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigError(pub String);

impl ConfigError {
    pub fn message(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for ConfigError {}

/// What Python's `str.strip()` takes for space.
fn is_python_space(character: char) -> bool {
    character.is_whitespace() || matches!(character, '\x1c'..='\x1f')
}

/// Python's `int(value)` of a JSON value: a whole number as it is, `True`
/// and `False` as 1 and 0, a float cut toward zero, a text read as decimal
/// (space around it, a sign, `_` between digits). Err with the message
/// Python's ValueError or TypeError carried.
fn python_int(value: &Value) -> Result<i128, ConfigError> {
    match value {
        Value::Bool(flag) => Ok(i128::from(*flag)),
        Value::Number(number) => {
            if let Some(whole) = number.as_i64() {
                Ok(whole.into())
            } else if let Some(whole) = number.as_u64() {
                Ok(whole.into())
            } else {
                let fraction = number.as_f64().unwrap_or(0.0);
                if fraction.is_nan() {
                    Err(ConfigError("cannot convert float NaN to integer".into()))
                } else if fraction.is_infinite() {
                    Err(ConfigError(
                        "cannot convert float infinity to integer".into(),
                    ))
                } else {
                    Ok(fraction.trunc() as i128)
                }
            }
        }
        Value::String(text) => {
            let invalid = || {
                ConfigError(format!(
                    "invalid literal for int() with base 10: {}",
                    python_repr(value)
                ))
            };
            let trimmed = text.trim_matches(is_python_space);
            let (negative, digits) = match trimmed.as_bytes().first() {
                Some(b'-') => (true, &trimmed[1..]),
                Some(b'+') => (false, &trimmed[1..]),
                _ => (false, trimmed),
            };
            if digits.is_empty()
                || digits.starts_with('_')
                || digits.ends_with('_')
                || digits.contains("__")
                || !digits.chars().all(|c| c.is_ascii_digit() || c == '_')
            {
                return Err(invalid());
            }
            let magnitude: i128 = digits.replace('_', "").parse().map_err(|_| invalid())?;
            Ok(if negative { -magnitude } else { magnitude })
        }
        Value::Null => Err(ConfigError(
            "int() argument must be a string, a bytes-like object or a real number, not 'NoneType'"
                .into(),
        )),
        Value::Array(_) => Err(ConfigError(
            "int() argument must be a string, a bytes-like object or a real number, not 'list'"
                .into(),
        )),
        Value::Object(_) => Err(ConfigError(
            "int() argument must be a string, a bytes-like object or a real number, not 'dict'"
                .into(),
        )),
    }
}

/// A microsecond interval as an IEC TIME literal. Whole milliseconds (the
/// common case - 10 ms, 50 ms) render as `T#<n>ms`; sub-millisecond
/// intervals fall back to `T#<n>us`.
fn time_literal(interval_us: i128) -> Result<String, ConfigError> {
    if interval_us <= 0 {
        return Err(ConfigError(format!(
            "task interval must be > 0 us (got {interval_us})"
        )));
    }
    if interval_us % 1000 == 0 {
        return Ok(format!("T#{}ms", interval_us / 1000));
    }
    Ok(format!("T#{interval_us}us"))
}

/// A member of `object`, as Python's `dict.get`; a list entry that is no
/// object has none (the Python raised AttributeError on it).
fn member<'a>(object: &'a Value, key: &str) -> Option<&'a Value> {
    object.as_object().and_then(|object| object.get(key))
}

/// The value when Python takes it for true (`x or default`).
fn truthy(value: Option<&Value>) -> Option<&Value> {
    value.filter(|value| counts_as_true(value))
}

/// A list member: `config.get(key) or []`. A value that is no list is
/// none (the Python looped over a non-empty object's keys and then failed
/// on them).
fn list_of<'a>(config: &'a Map<String, Value>, key: &str) -> &'a [Value] {
    match config.get(key) {
        Some(Value::Array(items)) => items,
        _ => &[],
    }
}

/// Render the CONFIGURATION/RESOURCE ST text for one project.
///
/// `config` shape (spec/task-config.md):
///
/// ```text
/// {
///   "name": "Config0", "resource": "Res0",
///   "tasks":     [{"name": str, "interval_us": int, "priority": int|None,
///                  "watchdog_us": int|None}],
///   "instances": [{"name": str, "pou": str, "task": str}],
/// }
/// ```
pub fn generate_configuration(config: &Map<String, Value>) -> Result<String, ConfigError> {
    let name = truthy(config.get("name")).map_or_else(|| "Config0".to_owned(), python_str);
    let resource = truthy(config.get("resource")).map_or_else(|| "Res0".to_owned(), python_str);
    let tasks = list_of(config, "tasks");
    let instances = list_of(config, "instances");

    if tasks.is_empty() {
        return Err(ConfigError("configuration has no tasks".into()));
    }

    let mut task_names: Vec<&Value> = Vec::new();
    for task in tasks {
        let Some(task_name) = truthy(member(task, "name")) else {
            return Err(ConfigError("a task is missing 'name'".into()));
        };
        // A set of names: `1`, `1.0` and `true` are one name to Python.
        if task_names
            .iter()
            .any(|known| python_equals(known, task_name))
        {
            return Err(ConfigError(format!(
                "duplicate task name {}",
                python_repr(task_name)
            )));
        }
        task_names.push(task_name);
    }

    let mut lines = vec![
        format!("CONFIGURATION {name}"),
        format!("{RESOURCE_INDENT}RESOURCE {resource} ON PLC"),
    ];

    // All TASK declarations first - matiec requires them grouped.
    for task in tasks {
        let task_name = member(task, "name").unwrap_or(&Value::Null);
        let Some(interval) = member(task, "interval_us").filter(|value| !value.is_null()) else {
            return Err(ConfigError(format!(
                "task {} is missing 'interval_us'",
                python_repr(task_name)
            )));
        };
        // watchdog_us is carried, not used here: it does not belong in the
        // IEC CONFIGURATION (there is no such attribute) but in the task
        // metadata the scan engine reads
        // (wasmplc-runtime-linux/spec/supervision.md §2). Validated at the
        // point of declaration so a typo fails the build rather than
        // silently leaving a task on the global deadline. `true` is the
        // whole number 1 to Python, and so a deadline of 1 us.
        if let Some(watchdog) = member(task, "watchdog_us").filter(|value| !value.is_null()) {
            let is_positive_whole = match watchdog {
                Value::Bool(flag) => *flag,
                // Past i64 is a u64, and so above zero.
                Value::Number(number) => number.as_i64().map_or(number.is_u64(), |whole| whole > 0),
                _ => false,
            };
            if !is_positive_whole {
                return Err(ConfigError(format!(
                    "task {}: watchdog_us must be a positive integer of microseconds (got {})",
                    python_repr(task_name),
                    python_repr(watchdog)
                )));
            }
        }
        let priority_text = match member(task, "priority").filter(|value| !value.is_null()) {
            None => String::new(),
            Some(priority) => format!(", PRIORITY := {}", python_int(priority)?),
        };
        lines.push(format!(
            "{ENTRY_INDENT}TASK {}(INTERVAL := {}{priority_text});",
            python_str(task_name),
            time_literal(python_int(interval)?)?
        ));
    }

    // Then every PROGRAM ... WITH ... : POU association.
    for instance in instances {
        let (Some(instance_name), Some(pou), Some(instance_task)) = (
            truthy(member(instance, "name")),
            truthy(member(instance, "pou")),
            truthy(member(instance, "task")),
        ) else {
            return Err(ConfigError(format!(
                "instance needs name/pou/task: {}",
                python_repr(instance)
            )));
        };
        if !task_names
            .iter()
            .any(|known| python_equals(known, instance_task))
        {
            return Err(ConfigError(format!(
                "instance {} is bound to unknown task {}",
                python_repr(instance_name),
                python_repr(instance_task)
            )));
        }
        lines.push(format!(
            "{ENTRY_INDENT}PROGRAM {} WITH {} : {};",
            python_str(instance_name),
            python_str(instance_task),
            python_str(pou)
        ));
    }

    lines.push(format!("{RESOURCE_INDENT}END_RESOURCE"));
    lines.push("END_CONFIGURATION".to_owned());
    Ok(lines.join("\n") + "\n")
}
