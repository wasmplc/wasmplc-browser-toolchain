//! iecf_module - iecf's output made a module of WasmPLC's ABI
//! (../iecf_module.py, function for function).
//!
//! iecf writes, for a CONFIGURATION `plant`: `plant.c`, `plant.h`, the
//! runtime header `iecf.h`, and `plant.symbols.json` - every variable once,
//! by its IEC path, and every type once (iecf's docs/c-output.md §6). This
//! reads that table and makes of it what the ABI wants
//! (wasmplc-core/spec/abi.md):
//!
//! - `wasmplc.symbols`, the flat list: an array, a structure and a function
//!   block instance expanded into their elementary values, each with an
//!   offset in the process image, the retain region or the aux region;
//! - `iecf_layout.h`, which tells `iecf_glue.c` where each of those values
//!   is: a symbol of iecf's table and the steps through its type. The glue
//!   walks iecf's own C tables along them, so no offset in the program's
//!   memory is worked out here - those are the C compiler's;
//! - `wasmplc.tasks`.
//!
//! Nothing is read off the program text, nor off iecf's C: the image's
//! sizes, the task table and the hierarchical addresses the program names
//! are in the JSON too (`"image"`, `"tasks"`, `"addresses"`, c-output.md
//! §6; iecf since b5a715b).
//!
//! # Reading iecf's table
//!
//! The table is taken as the JSON it is (`&serde_json::Value`), as the
//! Python took the dict `json.loads` gave. A key the Python read with
//! `table[key]` and that is not there was a KeyError, a traceback: iecf
//! wrote a table this toolchain does not know. That is a panic here, naming
//! the key - never a module made of a guess. The keys the Python read with
//! `.get` (`"image"`, `"tasks"`, `"addresses"`, `"partly"`, `"lines"`,
//! `"debug"`, a row's `"single"`, ...) are optional here too, and a missing
//! `"image"`, `"tasks"` or `"addresses"` is the SpecError saying this iecf
//! is too old.
//!
//! # Public API
//!
//! - `pub const MAX_SPACE_BYTES, MAX_RETAIN_BYTES, MAX_AUX_BYTES: i64`,
//!   `pub const MAX_RETAIN_VARS, MAX_DEBUG_FILES: usize`,
//!   `pub const REGION_RETAIN, REGION_AUX: u8` - what a runtime loads
//!   (wasmplc-runtime-linux/scan_engine.c).
//! - `pub use wasmplc_modkit::gen_layout::SpecError` - the Python raised
//!   gen_layout's SpecError; `Display` writes the message.
//! - `pub struct ImageSizes { pub input: i64, pub output: i64, pub memory: i64 }`
//!   and `pub fn image_sizes(table: &Value) -> Result<ImageSizes, SpecError>`
//!   - the Python's `{"I": .., "Q": .., "M": ..}`.
//! - `pub fn hierarchical_addresses(table: &Value) -> Result<Vec<String>, SpecError>`
//! - `pub struct IecfTask { pub c_name, pub interval_ns, pub priority, pub row,
//!   pub name, pub interval_us, pub divisor }` and
//!   `pub fn parse_tasks(table: &Value) -> Result<Vec<IecfTask>, SpecError>`;
//!   `IecfTask::to_value()` is the Python's dict, its keys in its order.
//! - `pub struct DebugFile { pub name: String, pub first_line: i64, pub line_count: i64 }`
//!   - one row of `debug_map`, the Python's `(name, first, count)`.
//! - `pub fn generate(gen_dir: &Path, py_tasks: Option<&[String]>,
//!   py_retain: Option<&[Value]>, debug_map: Option<&[DebugFile]>)
//!   -> Result<IecfLayout, GenerateError>` - writes `gen_dir/iecf_layout.h`.
//!   `py_retain` are collect_retain_fields' dicts; `path` and `type` are read.
//! - `pub struct IecfLayout { prefix, pi_symbols, pi_size, retain_symbols,
//!   tick_us, py_divisors, retain_size, aux_symbols, aux_size, tasks,
//!   skipped, debug_files }` (see the struct) and `IecfLayout::to_value()`,
//!   the Python's returned dict, its keys in its order. A symbol and a
//!   `skipped` entry are JSON objects (`Map<String, Value>`), as written
//!   into the custom sections and the build's notes.
//! - `pub struct LayoutTask { pub name, pub interval_us, pub divisor, pub priority }`
//! - `pub enum GenerateError { Spec(SpecError), Io(std::io::Error) }` - an
//!   OSError reading or writing `gen_dir` was the Python's traceback.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};
pub use wasmplc_modkit::gen_layout::SpecError;
use wasmplc_modkit::gen_layout::{iec_type, is_time_type};
use wasmplc_modkit::python_text::{python_repr, str_repr};

/// What a runtime loads (wasmplc-runtime-linux/scan_engine.c).
pub const MAX_SPACE_BYTES: i64 = 32768;
pub const MAX_RETAIN_BYTES: i64 = 16384;
pub const MAX_AUX_BYTES: i64 = 16384;
pub const MAX_RETAIN_VARS: usize = 512;
pub const MAX_DEBUG_FILES: usize = 16;

pub const REGION_RETAIN: u8 = 1;
pub const REGION_AUX: u8 = 2;

/// iecf's own bytes for the types the ABI holds otherwise
/// (wasmplc-core/spec/abi.md §6): (the glue's conversion, bytes in the
/// context). Every other type is the same bytes on both sides.
fn converted(type_name: &str) -> Option<(&'static str, i64)> {
    match type_name {
        "TIME" => Some(("WASMPLC_CONV_MS", 4)),
        "TOD" => Some(("WASMPLC_CONV_UMS", 4)),
        "DATE" | "DT" => Some(("WASMPLC_CONV_US", 4)),
        _ => None,
    }
}

/// The conversions that keep a value's bytes (iecf_glue.c's as they are).
const AS_IS: [&str; 2] = ["WASMPLC_CONV_COPY", "WASMPLC_CONV_STRING"];

const OLD_IECF: &str =
    "iecf's symbol table has no \"image\", \"tasks\" or \"addresses\" - this iecf \
                        is older than the toolchain needs (b5a715b, wasmplc-toolchain/wasmplc-build/IECF.md)";

/// What went wrong making the layout: what the Python raised as SpecError,
/// or reading and writing `gen_dir` (the Python's OSError).
#[derive(Debug)]
pub enum GenerateError {
    Spec(SpecError),
    Io(std::io::Error),
}

impl fmt::Display for GenerateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GenerateError::Spec(e) => write!(f, "{e}"),
            GenerateError::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for GenerateError {}

impl From<SpecError> for GenerateError {
    fn from(e: SpecError) -> Self {
        GenerateError::Spec(e)
    }
}

impl From<std::io::Error> for GenerateError {
    fn from(e: std::io::Error) -> Self {
        GenerateError::Io(e)
    }
}

/// A type with no row in wasmplc-core/spec/abi.md §6; the text is what
/// the Python's `str(exc)` gave, the type as a `skipped` entry names it.
struct Unsupported(String);

// ---- reading the JSON as the Python read the dict ----------------------

/// `d[key]`: iecf's table always has it; a table without it is one this
/// toolchain cannot read (the Python's KeyError).
fn key<'a>(d: &'a Value, name: &str) -> &'a Value {
    d.get(name).unwrap_or_else(|| {
        panic!(
            "iecf's symbol table: no {} where it is read",
            str_repr(name)
        )
    })
}

/// A JSON value Python takes as an int (`int(x)`, or a number used as one).
fn int(v: &Value) -> i64 {
    if let Some(n) = v.as_i64() {
        return n;
    }
    if let Some(f) = v.as_f64() {
        return f.trunc() as i64;
    }
    if let Some(b) = v.as_bool() {
        return b as i64;
    }
    if let Some(s) = v.as_str() {
        if let Ok(n) = s.trim().replace('_', "").parse::<i64>() {
            return n;
        }
    }
    panic!("iecf's symbol table: {} is not a number", python_repr(v))
}

/// A whole number of any size iecf writes (a ULINT subrange's limits).
fn wide_int(v: &Value) -> i128 {
    if let Some(n) = v.as_i64() {
        return n as i128;
    }
    if let Some(n) = v.as_u64() {
        return n as i128;
    }
    int(v) as i128
}

fn index(v: &Value) -> usize {
    usize::try_from(int(v))
        .unwrap_or_else(|_| panic!("iecf's symbol table: {} is no index", python_repr(v)))
}

fn text(v: &Value) -> &str {
    v.as_str()
        .unwrap_or_else(|| panic!("iecf's symbol table: {} is not a text", python_repr(v)))
}

fn list(v: &Value) -> &[Value] {
    v.as_array()
        .map(Vec::as_slice)
        .unwrap_or_else(|| panic!("iecf's symbol table: {} is not a list", python_repr(v)))
}

/// `str(x)` of a JSON value.
fn python_str(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => python_repr(other),
    }
}

/// Python's truth of a JSON value: `None`, `False`, 0, "", [] and {} are false.
fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64() != Some(0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
    }
}

/// A value present and not `None` (`d.get(key) is not None`).
fn present(v: Option<&Value>) -> Option<&Value> {
    v.filter(|v| !v.is_null())
}

fn type_at(table: &Value, type_index: usize) -> &Value {
    list(key(table, "types"))
        .get(type_index)
        .unwrap_or_else(|| panic!("iecf's symbol table: no type {type_index}"))
}

fn symbol_at(table: &Value, sym: usize) -> &Value {
    list(key(table, "symbols"))
        .get(sym)
        .unwrap_or_else(|| panic!("iecf's symbol table: no symbol {sym}"))
}

fn member_at(ty: &Value, step: usize) -> &Value {
    list(key(ty, "members"))
        .get(step)
        .unwrap_or_else(|| panic!("iecf's symbol table: no member {step}"))
}

/// Python's `a // b` and `a % b`, which floor.
fn floor_div(a: i64, b: i64) -> i64 {
    (a - floor_mod(a, b)) / b
}

fn floor_mod(a: i64, b: i64) -> i64 {
    ((a % b) + b) % b
}

fn gcd(a: i64, b: i64) -> i64 {
    let (mut a, mut b) = (a.abs(), b.abs());
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

/// `math.gcd(*values)`.
fn gcd_all(values: impl IntoIterator<Item = i64>) -> i64 {
    values.into_iter().fold(0, gcd)
}

// ---- the values under a variable ----------------------------------------

/// A structure's or an array's path and type, as a symbol has its `of`.
#[derive(Clone, Debug)]
struct Owner {
    path: String,
    type_name: String,
}

impl Owner {
    fn to_value(&self) -> Value {
        let mut m = Map::new();
        m.insert("path".into(), Value::from(self.path.clone()));
        m.insert("type".into(), Value::from(self.type_name.clone()));
        Value::Object(m)
    }
}

/// An elementary, enumerated, subrange or string type as a symbol has it.
#[derive(Clone, Debug)]
struct Elementary {
    type_name: String,
    size: i64,
    conv: &'static str,
    csize: i64,
    /// An enumeration's names.
    values: Option<Value>,
    /// A subrange's limits.
    range: Option<(i128, i128)>,
}

/// One elementary value, as the Python's leaf dicts held it: what `_walk`
/// and `_packed` give, and what `generate` adds on the way.
#[derive(Clone, Debug)]
struct Leaf {
    path: String,
    steps: Vec<usize>,
    flags: Vec<String>,
    fixed: bool,
    kept: bool,
    value: Elementary,
    of: Option<Owner>,
    /// A packed value's byte from its variable's.
    rel: i64,
    offset: i64,
    bit: Option<Value>,
    sym: usize,
    ctype: usize,
    region: u8,
}

impl Leaf {
    fn new(path: String, value: Elementary, of: Option<Owner>) -> Leaf {
        Leaf {
            path,
            steps: Vec::new(),
            flags: Vec::new(),
            fixed: false,
            kept: true,
            value,
            of,
            rel: 0,
            offset: 0,
            bit: None,
            sym: 0,
            ctype: 0,
            region: 0,
        }
    }
}

/// An elementary, enumerated, subrange or string type as a symbol has
/// it: {type, size, conv, csize}, an enumeration's `values`, a subrange's
/// `range`.
fn elementary(table: &Value, type_index: usize) -> Result<Elementary, Unsupported> {
    let mut t = type_at(table, type_index);
    let mut kind = text(key(t, "kind"));
    if kind == "string" {
        let size = int(key(t, "length")) + 1;
        return Ok(Elementary {
            type_name: "STRING".into(),
            size,
            conv: "WASMPLC_CONV_STRING",
            csize: size,
            values: None,
            range: None,
        });
    }
    let mut limits = None;
    if kind == "subrange" {
        // Held as its base integer; the glue keeps a value written from
        // outside within its limits, as iecf clamps the program's own
        // stores (iecf's docs/c-output.md §6).
        limits = Some((wide_int(key(t, "low")), wide_int(key(t, "high"))));
        t = type_at(table, index(key(t, "base")));
        kind = text(key(t, "kind"));
    }
    let mut values = None;
    if kind == "enum" {
        // Held as its base integer; its names go with the symbol.
        values = present(Some(key(t, "values"))).cloned();
        t = type_at(table, index(key(t, "base")));
        kind = text(key(t, "kind"));
    }
    let unsupported = || Unsupported(python_str(key(type_at(table, type_index), "name")));
    if kind != "elementary" {
        return Err(unsupported());
    }
    let name = text(key(t, "name"));
    let Some(iec) = iec_type(name).filter(|_| name != "STRING") else {
        return Err(unsupported());
    };
    let size = iec.size as i64;
    let (conv, csize) = converted(name).unwrap_or(("WASMPLC_CONV_COPY", size));
    Ok(Elementary {
        type_name: name.to_owned(),
        size,
        conv,
        csize,
        values,
        range: limits,
    })
}

/// An array's elements in the order C holds them (row-major), each as
/// IEC writes its index: `[2,1]`.
fn indices(dims: &[Value]) -> Vec<(i64, String)> {
    let bounds: Vec<(i64, i64)> = dims
        .iter()
        .map(|d| {
            let d = list(d);
            (int(&d[0]), int(&d[1]))
        })
        .collect();
    let counts: Vec<i64> = bounds.iter().map(|(lo, hi)| hi - lo + 1).collect();
    let total: i64 = counts.iter().product();
    (0..total.max(0))
        .map(|flat| {
            let mut rest = flat;
            let mut idx = Vec::new();
            for ((lo, _), count) in bounds.iter().rev().zip(counts.iter().rev()) {
                idx.push(lo + floor_mod(rest, *count));
                rest = floor_div(rest, *count);
            }
            let written: Vec<String> = idx.iter().rev().map(i64::to_string).collect();
            (flat, format!("[{}]", written.join(",")))
        })
        .collect()
}

fn dims_of(t: &Value) -> &[Value] {
    list(key(t, "dims"))
}

/// The elementary values under one variable, in the order they lie. A
/// member with no representation is left out and named in `skipped`; an
/// array of such raises, for its owner to name once. Each says if a warm
/// start keeps it (`kept`): under an instance in the region only for what
/// its type keeps (RETAIN_MEMBERS_ONLY, iecf's docs/c-output.md §6), only
/// what lies under a member its type marks RETAIN is.
#[allow(clippy::too_many_arguments)]
fn walk(
    table: &Value,
    type_index: usize,
    path: &str,
    steps: &[usize],
    flags: &[String],
    of: Option<&Owner>,
    skipped: &mut Vec<Map<String, Value>>,
    fixed: bool,
    kept: bool,
) -> Result<Vec<Leaf>, Unsupported> {
    let t = type_at(table, type_index);
    let kind = text(key(t, "kind"));
    let type_name = python_str(key(t, "name"));
    if kind == "struct" || kind == "block" {
        let own;
        let mut of = of;
        if kind == "struct" && of.is_none() {
            own = Owner {
                path: path.to_owned(),
                type_name: type_name.clone(),
            };
            of = Some(&own);
        }
        // A chart's step or action: its state is the chart's to move, not
        // a value to write from outside (wasmplc-core/spec/abi.md §5c).
        let fixed = fixed || (kind == "block" && (type_name == "STEP" || type_name == "ACTION"));
        let mut leaves = Vec::new();
        for (i, member) in list(key(t, "members")).iter().enumerate() {
            let member_flags_raw: Vec<&str> = list(key(member, "flags")).iter().map(text).collect();
            let mut member_flags: Vec<String> = flags.to_vec();
            if kind == "block" {
                // A block's inputs and outputs say so; its own variables
                // and what lies inside them carry nothing.
                member_flags = member_flags_raw
                    .iter()
                    .filter(|f| **f == "INPUT" || **f == "OUTPUT")
                    .map(|f| f.to_lowercase())
                    .collect();
            }
            if member_flags_raw.contains(&"CONSTANT") {
                continue;
            }
            let member_name = python_str(key(member, "name"));
            // A step's X and an action's Q say what they are: what the
            // chart's editor watches, and the steps in this order are the
            // manual mode's index space (spec/debugging.md §2).
            if type_name == "STEP" && member_name == "X" && kind == "block" {
                member_flags = vec!["sfc-step".into()];
            } else if type_name == "ACTION" && member_name == "Q" && kind == "block" {
                member_flags = vec!["sfc-action".into()];
            }
            let member_kept = kept
                || (kind == "block"
                    && member_flags_raw.contains(&"RETAIN")
                    && !member_flags_raw.contains(&"RETAIN_MEMBERS_ONLY"));
            let member_path = format!("{path}.{member_name}");
            let mut member_steps = steps.to_vec();
            member_steps.push(i);
            match walk(
                table,
                index(key(member, "type")),
                &member_path,
                &member_steps,
                &member_flags,
                of,
                skipped,
                fixed,
                member_kept,
            ) {
                Ok(more) => leaves.extend(more),
                Err(Unsupported(why)) => skipped.push(skipped_entry(&member_path, &why, None)),
            }
        }
        return Ok(leaves);
    }
    if kind == "array" {
        let own;
        let mut of = of;
        if of.is_none() {
            own = Owner {
                path: path.to_owned(),
                type_name: type_name.clone(),
            };
            of = Some(&own);
        }
        let element = index(key(t, "of"));
        let mut leaves = Vec::new();
        for (flat, idx) in indices(dims_of(t)) {
            let mut element_steps = steps.to_vec();
            element_steps.push(flat as usize);
            leaves.extend(walk(
                table,
                element,
                &format!("{path}{idx}"),
                &element_steps,
                flags,
                of,
                skipped,
                fixed,
                kept,
            )?);
        }
        return Ok(leaves);
    }
    if matches!(kind, "elementary" | "enum" | "string" | "subrange") {
        let mut leaf = Leaf::new(path.to_owned(), elementary(table, type_index)?, of.cloned());
        leaf.steps = steps.to_vec();
        leaf.flags = flags.to_vec();
        leaf.fixed = fixed;
        leaf.kept = kept;
        return Ok(vec![leaf]);
    }
    Err(Unsupported(format!("{type_name} ({kind})")))
}

fn skipped_entry(path: &str, type_name: &str, why: Option<String>) -> Map<String, Value> {
    let mut m = Map::new();
    m.insert("path".into(), Value::from(path));
    m.insert("type".into(), Value::from(type_name));
    if let Some(why) = why {
        m.insert("why".into(), Value::from(why));
    }
    m
}

/// A value's place in the context, as a constant expression of iecf's
/// symbol table as constants in <p>.h (iecf's docs/c-output.md §6): its
/// symbol's offset, then each step's - an element's index times its
/// type's size, a member's offset. The C compiler works it out; nothing
/// of iecf's table is read at run time. With the type it ends at, whose
/// size the glue checks as it is compiled.
fn at(table: &Value, upper: &str, sym: usize, steps: &[usize]) -> (String, usize) {
    let mut t = index(key(symbol_at(table, sym), "type"));
    let mut parts = vec![format!("{upper}_SYM_{sym}")];
    for &step in steps {
        let ty = type_at(table, t);
        if text(key(ty, "kind")) == "array" {
            let element = index(key(ty, "of"));
            parts.push(format!("{step}u * {upper}_TYPE_{element}_SIZE"));
            t = element;
        } else {
            parts.push(format!("{upper}_TYPE_{t}_MEMBER_{step}"));
            t = index(key(member_at(ty, step), "type"));
        }
    }
    (parts.join(" + "), t)
}

/// A variable at an address, its parts back to back from its byte, each
/// its own width (c-output.md §4): {path, type, size, rel}.
fn packed(
    table: &Value,
    type_index: usize,
    path: &str,
    of: Option<&Owner>,
) -> Result<Vec<Leaf>, Unsupported> {
    let t = type_at(table, type_index);
    let kind = text(key(t, "kind"));
    let type_name = python_str(key(t, "name"));
    let owner = || {
        of.cloned().unwrap_or(Owner {
            path: path.to_owned(),
            type_name: type_name.clone(),
        })
    };
    let (parts, of): (Vec<(usize, String)>, Owner) = if kind == "struct" {
        let parts = list(key(t, "members"))
            .iter()
            .map(|m| {
                (
                    index(key(m, "type")),
                    format!("{path}.{}", python_str(key(m, "name"))),
                )
            })
            .collect();
        (parts, owner())
    } else if kind == "array" {
        let element = index(key(t, "of"));
        let parts = indices(dims_of(t))
            .into_iter()
            .map(|(_, idx)| (element, format!("{path}{idx}")))
            .collect();
        (parts, owner())
    } else {
        if !matches!(kind, "elementary" | "enum" | "string" | "subrange") {
            return Err(Unsupported(format!("{type_name} ({kind})")));
        }
        let value = elementary(table, type_index)?;
        if is_time_type(&value.type_name) {
            // In the image a TIME is iecf's 32 bits, not the ABI's 64.
            return Err(Unsupported(type_name));
        }
        return Ok(vec![Leaf::new(path.to_owned(), value, of.cloned())]);
    };
    let mut leaves: Vec<Leaf> = Vec::new();
    let mut at = 0;
    for (part_type, part_path) in parts {
        for mut leaf in packed(table, part_type, &part_path, Some(&of))? {
            leaf.rel += at;
            leaves.push(leaf);
        }
        if let Some(last) = leaves.last() {
            at = last.rel + last.value.size;
        }
    }
    Ok(leaves)
}

/// The bytes of %I, %Q and %M the program addresses (`"image"`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ImageSizes {
    pub input: i64,
    pub output: i64,
    pub memory: i64,
}

/// The bytes of %I, %Q and %M the program addresses (`"image"`).
pub fn image_sizes(table: &Value) -> Result<ImageSizes, SpecError> {
    let Some(image) = table.get("image").filter(|v| v.is_object()) else {
        return Err(SpecError::new(OLD_IECF));
    };
    let sizes = [
        ('I', int(key(image, "I"))),
        ('Q', int(key(image, "Q"))),
        ('M', int(key(image, "M"))),
    ];
    for (area, n) in sizes {
        if n > MAX_SPACE_BYTES {
            return Err(SpecError::new(format!(
                "the program addresses {n} bytes of %{area}, over the \
                 {MAX_SPACE_BYTES}-byte cap of a process image area"
            )));
        }
    }
    Ok(ImageSizes {
        input: sizes[0].1,
        output: sizes[1].1,
        memory: sizes[2].1,
    })
}

/// The hierarchical addresses the program names (`"addresses"`,
/// c-output.md §4 and §6), as written: declared at, in a body or by
/// VAR_CONFIG. Where one is only the target's hardware says, and the
/// process image has no place for it (wasmplc-core/spec/abi.md §2a).
pub fn hierarchical_addresses(table: &Value) -> Result<Vec<String>, SpecError> {
    let Some(rows) = table.get("addresses").and_then(Value::as_array) else {
        return Err(SpecError::new(OLD_IECF));
    };
    Ok(rows
        .iter()
        .map(|row| python_str(key(row, "text")))
        .collect())
}

/// One TASK of iecf's table, as the Python's dict had it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IecfTask {
    /// `<RESOURCE>__<TASK>`, iecf's C name.
    pub c_name: String,
    pub interval_ns: i64,
    pub priority: i64,
    /// Its row in iecf's table, `task_run`'s index.
    pub row: usize,
    /// The task's own name, or `RESOURCE.TASK` with several resources.
    pub name: String,
    pub interval_us: i64,
    /// Its interval over the tick's.
    pub divisor: i64,
}

impl IecfTask {
    /// The Python's dict, its keys in its order.
    pub fn to_value(&self) -> Value {
        let mut m = Map::new();
        m.insert("c_name".into(), Value::from(self.c_name.clone()));
        m.insert("interval_ns".into(), Value::from(self.interval_ns));
        m.insert("priority".into(), Value::from(self.priority));
        m.insert("row".into(), Value::from(self.row));
        m.insert("name".into(), Value::from(self.name.clone()));
        m.insert("interval_us".into(), Value::from(self.interval_us));
        m.insert("divisor".into(), Value::from(self.divisor));
        Value::Object(m)
    }
}

/// iecf's task table (`"tasks"`, c-output.md §3 and §6), in its order -
/// the order the glue runs the tasks of one tick in, and `task_run`'s
/// index.
pub fn parse_tasks(table: &Value) -> Result<Vec<IecfTask>, SpecError> {
    let Some(rows) = table.get("tasks").and_then(Value::as_array) else {
        return Err(SpecError::new(OLD_IECF));
    };
    if rows.is_empty() {
        return Err(SpecError::new(
            "the CONFIGURATION has no TASK - a module needs one to run",
        ));
    }
    let mut tasks: Vec<IecfTask> = Vec::new();
    for row in rows {
        let name = text(key(row, "name")).to_owned();
        let interval_ns = int(key(row, "interval_ns"));
        let said = name.replace("__", ".");
        if truthy(row.get("single")) {
            return Err(SpecError::new(format!(
                "TASK {said}: SINGLE is not supported yet - INTERVAL tasks only (wasmplc-core/spec/abi.md §3)"
            )));
        }
        if truthy(row.get("interval_variable")) {
            return Err(SpecError::new(format!(
                "TASK {said}: an INTERVAL that is a variable is not supported yet (wasmplc-core/spec/abi.md §3)"
            )));
        }
        if name.ends_with("_default") && interval_ns == 0 {
            return Err(SpecError::new(
                "a PROGRAM has no TASK - give each program instance one, \
                 `PROGRAM p WITH t : main;` (wasmplc-core/spec/abi.md §3)",
            ));
        }
        if interval_ns <= 0 {
            return Err(SpecError::new(format!(
                "TASK {said} has no INTERVAL - INTERVAL tasks only (wasmplc-core/spec/abi.md §3)"
            )));
        }
        if interval_ns % 1000 != 0 {
            return Err(SpecError::new(format!(
                "TASK {said}: an INTERVAL is whole microseconds"
            )));
        }
        let row_index = tasks.len();
        tasks.push(IecfTask {
            c_name: name,
            interval_ns,
            priority: int(key(row, "priority")),
            row: row_index,
            name: String::new(),
            interval_us: 0,
            divisor: 0,
        });
    }
    // A task is `<RESOURCE>__<TASK>`; with one resource, the usual case,
    // the task's own name says it all.
    let resources: BTreeSet<&str> = tasks
        .iter()
        .map(|t| {
            t.c_name
                .split_once("__")
                .map_or("", |(resource, _)| resource)
        })
        .collect();
    let single_resource = resources.len() == 1;
    let tick = gcd_all(tasks.iter().map(|t| t.interval_ns));
    for t in &mut tasks {
        let (resource, own) = t.c_name.rsplit_once("__").unwrap_or(("", &t.c_name));
        t.name = if single_resource || resource.is_empty() {
            own.to_owned()
        } else {
            format!("{resource}.{own}")
        };
        t.interval_us = floor_div(t.interval_ns, 1000);
        t.divisor = floor_div(t.interval_ns, tick);
    }
    Ok(tasks)
}

/// Natural alignment, in order (wasmplc-core/spec/abi.md §6): a string
/// aligns to a byte, a scalar to its size. Returns the end, unpadded.
fn place(leaves: &mut [&mut Leaf], start: i64) -> i64 {
    let mut at = start;
    for leaf in leaves.iter_mut() {
        let align = if leaf.value.type_name == "STRING" {
            1
        } else {
            leaf.value.size
        };
        at = floor_div(at + align - 1, align) * align;
        leaf.offset = at;
        at += leaf.value.size;
    }
    at
}

/// One variable's values laid out as iecf's C has them, so that the glue
/// copies what lies alike on both sides as one block (iecf_glue.c, plan):
/// in order, with natural alignment, and a value converted on its way - a
/// time, iecf's 32 bits and the ABI's 64 - leaving a hole of its C size
/// where the C holds it, its own place after the variable's other values.
/// A hole no value follows is left out: a lone TIME, or an array of them,
/// lies as before. Returns the end, unpadded.
fn place_variable(leaves: &mut [Leaf], start: i64) -> i64 {
    let mut at = start;
    let mut end = start;
    let mut converted: Vec<&mut Leaf> = Vec::new();
    for leaf in leaves.iter_mut() {
        if AS_IS.contains(&leaf.value.conv) {
            let align = if leaf.value.type_name == "STRING" {
                1
            } else {
                leaf.value.size
            };
            at = floor_div(at + align - 1, align) * align;
            leaf.offset = at;
            at += leaf.value.size;
            end = at;
        } else {
            let csize = leaf.value.csize;
            at = floor_div(at + csize - 1, csize) * csize + csize;
            converted.push(leaf);
        }
    }
    place(&mut converted, end)
}

/// A symbol of the flat list: {path, type, offset, size, flags, bit?, of?, values?}.
fn symbol(leaf: &Leaf, flags: Vec<String>) -> Map<String, Value> {
    let mut m = Map::new();
    m.insert("path".into(), Value::from(leaf.path.clone()));
    m.insert("type".into(), Value::from(leaf.value.type_name.clone()));
    m.insert("offset".into(), Value::from(leaf.offset));
    m.insert("size".into(), Value::from(leaf.value.size));
    m.insert(
        "flags".into(),
        Value::Array(flags.into_iter().map(Value::from).collect()),
    );
    if let Some(bit) = present(leaf.bit.as_ref()) {
        m.insert("bit".into(), bit.clone());
    }
    if let Some(of) = &leaf.of {
        m.insert("of".into(), of.to_value());
    }
    if let Some(values) = present(leaf.value.values.as_ref()) {
        m.insert("values".into(), values.clone());
    }
    m
}

/// One row of a debug build's `debug_map`: which lines of the text iecf
/// read are one of the user's files.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DebugFile {
    pub name: String,
    pub first_line: i64,
    pub line_count: i64,
}

/// A task the glue runs, as `wasmplc.tasks` has it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LayoutTask {
    pub name: String,
    pub interval_us: i64,
    pub divisor: i64,
    pub priority: i64,
}

/// What [`generate`] returns: the Python's dict, field for key.
#[derive(Clone, Debug, PartialEq)]
pub struct IecfLayout {
    /// The CONFIGURATION's name, iecf's file and C prefix.
    pub prefix: String,
    pub pi_symbols: Vec<Map<String, Value>>,
    pub pi_size: i64,
    pub retain_symbols: Vec<Map<String, Value>>,
    pub tick_us: i64,
    /// Each Python task's divisor of `tick_us`, by its name uppercased, in
    /// iecf's task order.
    pub py_divisors: Vec<(String, i64)>,
    pub retain_size: i64,
    pub aux_symbols: Vec<Map<String, Value>>,
    pub aux_size: i64,
    pub tasks: Vec<LayoutTask>,
    /// The variables that are no symbol, each with why: {path, type, why?}.
    pub skipped: Vec<Map<String, Value>>,
    pub debug_files: Vec<String>,
}

fn objects(items: &[Map<String, Value>]) -> Value {
    Value::Array(items.iter().cloned().map(Value::Object).collect())
}

impl IecfLayout {
    /// The Python's returned dict, its keys in its order.
    pub fn to_value(&self) -> Value {
        let mut m = Map::new();
        m.insert("prefix".into(), Value::from(self.prefix.clone()));
        m.insert("pi_symbols".into(), objects(&self.pi_symbols));
        m.insert("pi_size".into(), Value::from(self.pi_size));
        m.insert("retain_symbols".into(), objects(&self.retain_symbols));
        m.insert("tick_us".into(), Value::from(self.tick_us));
        let divisors: Map<String, Value> = self
            .py_divisors
            .iter()
            .map(|(name, d)| (name.clone(), Value::from(*d)))
            .collect();
        m.insert("py_divisors".into(), Value::Object(divisors));
        m.insert("retain_size".into(), Value::from(self.retain_size));
        m.insert("aux_symbols".into(), objects(&self.aux_symbols));
        m.insert("aux_size".into(), Value::from(self.aux_size));
        let tasks = self
            .tasks
            .iter()
            .map(|t| {
                let mut row = Map::new();
                row.insert("name".into(), Value::from(t.name.clone()));
                row.insert("interval_us".into(), Value::from(t.interval_us));
                row.insert("divisor".into(), Value::from(t.divisor));
                row.insert("priority".into(), Value::from(t.priority));
                Value::Object(row)
            })
            .collect();
        m.insert("tasks".into(), Value::Array(tasks));
        m.insert("skipped".into(), objects(&self.skipped));
        m.insert(
            "debug_files".into(),
            Value::Array(self.debug_files.iter().cloned().map(Value::from).collect()),
        );
        Value::Object(m)
    }
}

/// `{"I": ["input"], "Q": ["output"]}.get(area, [])`.
fn io_flags(area: &str) -> Vec<String> {
    match area {
        "I" => vec!["input".into()],
        "Q" => vec!["output".into()],
        _ => Vec::new(),
    }
}

/// What `iecf build` wrote in `gen_dir`, made the module's layout: writes
/// `iecf_layout.h` beside it and returns {prefix, pi_symbols, pi_size,
/// retain_symbols, retain_size, aux_symbols, aux_size, tasks, skipped} -
/// `skipped` the variables that are no symbol, each with why.
///
/// `py_tasks` names the TASKs Python runs (spec/languages.md §4). They are
/// declared to iecf with no program, so they are in its table and in the
/// tick; they are not the glue's to run and not in `tasks`, and
/// `py_divisors` gives each its divisor of `tick_us`. `py_retain` are
/// Python's RETAIN keys ({path, type, ...}), fields of the retain region
/// after iecf's values, which only the bridge reads and writes.
///
/// `debug_map` is given for a debug build (`iecf build --debug`): which
/// lines of the text iecf read are which of the user's files, as (name,
/// first line, line count). The files that have a line a statement can
/// stop at are `debug_files`, and a breakpoint's file is its index there
/// (the `wasmplc.debug` section, spec/debugging.md §2c).
pub fn generate(
    gen_dir: &Path,
    py_tasks: Option<&[String]>,
    py_retain: Option<&[Value]>,
    debug_map: Option<&[DebugFile]>,
) -> Result<IecfLayout, GenerateError> {
    let tables = symbol_tables(gen_dir)?;
    if tables.is_empty() {
        return Err(SpecError::new(
            "iecf wrote no symbol table - the project needs a CONFIGURATION",
        )
        .into());
    }
    if tables.len() > 1 {
        let names: Vec<String> = tables
            .iter()
            .map(|t| {
                let name = t.file_name().unwrap_or_default().to_string_lossy();
                name.strip_suffix(".symbols.json")
                    .unwrap_or(&name)
                    .to_owned()
            })
            .collect();
        return Err(SpecError::new(format!(
            "the project has several CONFIGURATIONs ({}) - a module is one",
            names.join(", ")
        ))
        .into());
    }
    let table: Value = serde_json::from_str(&std::fs::read_to_string(&tables[0])?)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let prefix = text(key(&table, "configuration")).to_owned();
    let upper = prefix.to_uppercase();
    let header = gen_dir.join(format!("{prefix}.h"));
    if !list(key(&table, "symbols")).is_empty()
        && header.exists()
        && !std::fs::read_to_string(&header)?.contains(&format!("#define {upper}_SYM_0 "))
    {
        return Err(SpecError::new(
            "iecf's header has no symbol table as constants (`<CFG>_SYM_<i>`, iecf's \
             c-output.md §6, 2026-11-26) - this iecf is older than the toolchain needs",
        )
        .into());
    }
    let hierarchical = hierarchical_addresses(&table)?;
    if let Some(first) = hierarchical.first() {
        return Err(SpecError::new(format!(
            "the program names a hierarchical address ({first}) - not part of \
             the process image (wasmplc-core/spec/abi.md §2a)"
        ))
        .into());
    }
    let sizes = image_sizes(&table)?;
    let base = |area: &str| match area {
        "I" => 0,
        "Q" => sizes.input,
        "M" => sizes.input + sizes.output,
        other => panic!("iecf's symbol table: no area {}", str_repr(other)),
    };
    let all_tasks = parse_tasks(&table)?;
    let python: BTreeSet<String> = py_tasks
        .unwrap_or_default()
        .iter()
        .map(|name| name.to_uppercase())
        .collect();
    let tasks: Vec<&IecfTask> = all_tasks
        .iter()
        .filter(|t| !python.contains(&t.name.to_uppercase()))
        .collect();
    let declared: BTreeSet<String> = all_tasks.iter().map(|t| t.name.to_uppercase()).collect();
    if let Some(missing) = python.iter().find(|name| !declared.contains(*name)) {
        return Err(SpecError::new(format!(
            "Python task {} is not a TASK of the CONFIGURATION",
            str_repr(missing)
        ))
        .into());
    }
    let tick_ns = gcd_all(all_tasks.iter().map(|t| t.interval_ns));

    // A `*` variable whose address the build fixed - VAR_CONFIG's, or one
    // the compiler placed - by its path (`"partly"`, c-output.md §6): in
    // the image as a located one, at its address (wasmplc-core/spec/abi.md §2a).
    let mut partly: BTreeMap<String, &Value> = BTreeMap::new();
    if let Some(rows) = table.get("partly") {
        for row in list(rows) {
            partly.insert(text(key(row, "path")).to_owned(), row);
        }
    }
    let mut skipped: Vec<Map<String, Value>> = Vec::new();
    let mut pi_symbols: Vec<Map<String, Value>> = Vec::new();
    let mut retain: Vec<Leaf> = Vec::new();
    let mut aux: Vec<Leaf> = Vec::new();
    let mut aux_end = 0;
    let mut retain_end = 4; // the magic word first (wasmplc-core/spec/abi.md §5)
    for (sym_index, sym) in list(key(&table, "symbols")).iter().enumerate() {
        let path = text(key(sym, "path"));
        let flags: Vec<&str> = list(key(sym, "flags")).iter().map(text).collect();
        let sym_type = index(key(sym, "type"));
        let type_name = python_str(key(type_at(&table, sym_type), "name"));
        if flags.contains(&"PARTLY") {
            if !partly.contains_key(path) {
                skipped.push(skipped_entry(
                    path,
                    &type_name,
                    Some("an address VAR_CONFIG gives".into()),
                ));
            }
            continue;
        }
        if let Some(area) = sym.get("area") {
            let leaves = match packed(&table, sym_type, path, None) {
                Ok(leaves) => leaves,
                Err(Unsupported(why)) => {
                    skipped.push(skipped_entry(path, &why, None));
                    continue;
                }
            };
            let area = text(area);
            let io = io_flags(area);
            for mut leaf in leaves {
                leaf.offset = base(area) + int(key(sym, "byte")) + leaf.rel;
                if let Some(bit) = sym.get("bit") {
                    leaf.bit = Some(bit.clone());
                }
                pi_symbols.push(symbol(&leaf, io.clone()));
            }
            continue;
        }
        let mut leaves = match walk(
            &table,
            sym_type,
            path,
            &[],
            &[],
            None,
            &mut skipped,
            false,
            !flags.contains(&"RETAIN_MEMBERS_ONLY"),
        ) {
            Ok(leaves) => leaves,
            Err(Unsupported(why)) => {
                skipped.push(skipped_entry(path, &why, None));
                continue;
            }
        };
        for leaf in &mut leaves {
            leaf.sym = sym_index;
            leaf.ctype = at(&table, &upper, sym_index, &leaf.steps).1;
        }
        if flags.contains(&"RETAIN") {
            // An instance kept only for its RETAIN members: those carried
            // across, the rest shown as any variable is.
            let (mut carried, rest): (Vec<Leaf>, Vec<Leaf>) =
                leaves.into_iter().partition(|l| l.kept);
            retain_end = place_variable(&mut carried, retain_end);
            retain.extend(carried);
            leaves = rest;
            if leaves.is_empty() {
                continue;
            }
        }
        let end = place_variable(&mut leaves, aux_end);
        if end > MAX_AUX_BYTES {
            skipped.push(skipped_entry(
                path,
                &type_name,
                Some(format!(
                    "more than the {MAX_AUX_BYTES} bytes a runtime shows"
                )),
            ));
            continue;
        }
        aux_end = end;
        aux.extend(leaves);
    }

    for (path, row) in &partly {
        let row_type = index(key(row, "type"));
        let leaves = match packed(&table, row_type, path, None) {
            Ok(leaves) => leaves,
            Err(Unsupported(why)) => {
                skipped.push(skipped_entry(path, &why, None));
                continue;
            }
        };
        let area = text(key(row, "area"));
        let mut flags = io_flags(area);
        if truthy(row.get("placed")) {
            flags.push("placed".into());
        }
        for mut leaf in leaves {
            leaf.offset = base(area) + int(key(row, "byte")) + leaf.rel;
            if let Some(bit) = row.get("bit") {
                leaf.bit = Some(bit.clone());
            }
            pi_symbols.push(symbol(&leaf, flags.clone()));
        }
    }
    // A block's `*` member was walked to its reference and named skipped:
    // one with an address is a symbol now.
    skipped.retain(|s| !partly.contains_key(s["path"].as_str().unwrap_or_default()));

    if retain.len() > MAX_RETAIN_VARS {
        let mut counts: Vec<(String, usize)> = Vec::new();
        for leaf in &retain {
            let name = text(key(symbol_at(&table, leaf.sym), "path"));
            match counts.iter_mut().find(|(n, _)| n == name) {
                Some((_, count)) => *count += 1,
                None => counts.push((name.to_owned(), 1)),
            }
        }
        counts.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
        let largest: Vec<String> = counts
            .iter()
            .take(3)
            .map(|(name, n)| format!("{name} holds {n}"))
            .collect();
        return Err(SpecError::new(format!(
            "{} retained values - a runtime carries {MAX_RETAIN_VARS} across \
             a program change, an array counting each element: {}. Remove RETAIN from it, \
             or keep fewer values",
            retain.len(),
            largest.join(", ")
        ))
        .into());
    }
    // Python's RETAIN keys after them: fields of the region alone.
    let mut py_fields: Vec<Leaf> = py_retain
        .unwrap_or_default()
        .iter()
        .map(|f| {
            let type_name = text(key(f, "type"));
            let size = iec_type(type_name)
                .unwrap_or_else(|| panic!("no IEC type {}", str_repr(type_name)))
                .size as i64;
            Leaf::new(
                text(key(f, "path")).to_owned(),
                Elementary {
                    type_name: type_name.to_owned(),
                    size,
                    conv: "WASMPLC_CONV_COPY",
                    csize: size,
                    values: None,
                    range: None,
                },
                None,
            )
        })
        .collect();
    if retain.len() + py_fields.len() > MAX_RETAIN_VARS {
        return Err(SpecError::new(format!(
            "{} retained values with Python's - a runtime \
             carries {MAX_RETAIN_VARS} across a program change",
            retain.len() + py_fields.len()
        ))
        .into());
    }
    let retain_size = {
        let mut refs: Vec<&mut Leaf> = py_fields.iter_mut().collect();
        place(&mut refs, retain_end)
    };
    let retain_size = floor_div(retain_size + 7, 8) * 8;
    if retain_size > MAX_RETAIN_BYTES {
        return Err(SpecError::new(format!(
            "the retained variables take {retain_size} bytes - a runtime holds {MAX_RETAIN_BYTES}"
        ))
        .into());
    }
    let aux_size = floor_div(aux_end + 7, 8) * 8;

    for leaf in &mut retain {
        leaf.region = REGION_RETAIN;
    }
    for leaf in &mut aux {
        leaf.region = REGION_AUX;
    }
    let mut debug_rows: Vec<&DebugFile> = Vec::new();
    if let Some(debug_map) = debug_map {
        if !truthy(table.get("debug")) {
            return Err(SpecError::new(
                "iecf wrote no debug build - `iecf build --debug` gives one",
            )
            .into());
        }
        let stops: BTreeSet<i64> = match table.get("lines") {
            Some(lines) => list(lines).iter().map(|e| int(key(e, "line"))).collect(),
            None => BTreeSet::new(),
        };
        debug_rows = debug_map
            .iter()
            .filter(|row| {
                stops
                    .iter()
                    .any(|line| row.first_line <= *line && *line < row.first_line + row.line_count)
            })
            .collect();
        if debug_rows.len() > MAX_DEBUG_FILES {
            return Err(SpecError::new(format!(
                "a debug build names {MAX_DEBUG_FILES} files and this project has \
                 {} with statements - a runtime's breakpoint table is that long",
                debug_rows.len()
            ))
            .into());
        }
    }
    let placed: Vec<&Leaf> = retain.iter().chain(aux.iter()).collect();
    write_layout(
        gen_dir,
        &table,
        &prefix,
        &tasks,
        tick_ns,
        &placed,
        retain_size,
        aux_size,
        &debug_rows,
    )?;
    let mut retain_symbols: Vec<Map<String, Value>> = Vec::new();
    for f in retain.iter().chain(py_fields.iter()) {
        let mut flags = vec!["retain".to_owned()];
        flags.extend(f.flags.iter().cloned());
        retain_symbols.push(symbol(f, flags));
    }
    Ok(IecfLayout {
        prefix,
        pi_symbols,
        pi_size: sizes.input + sizes.output + sizes.memory,
        retain_symbols,
        tick_us: floor_div(tick_ns, 1000),
        py_divisors: all_tasks
            .iter()
            .filter(|t| python.contains(&t.name.to_uppercase()))
            .map(|t| (t.name.to_uppercase(), t.divisor))
            .collect(),
        retain_size,
        aux_symbols: aux
            .iter()
            .map(|f| {
                let mut flags = f.flags.clone();
                flags.push("aux".into());
                symbol(f, flags)
            })
            .collect(),
        aux_size,
        tasks: tasks
            .iter()
            .map(|t| LayoutTask {
                name: t.name.clone(),
                interval_us: t.interval_us,
                divisor: t.divisor,
                priority: t.priority,
            })
            .collect(),
        skipped,
        debug_files: debug_rows.iter().map(|row| row.name.clone()).collect(),
    })
}

/// `sorted(gen_dir.glob("*.symbols.json"))`: pathlib's `*` takes a name
/// starting with a dot too, and the paths sort by name within one folder.
fn symbol_tables(gen_dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    let entries = match std::fs::read_dir(gen_dir) {
        Ok(entries) => entries,
        // A folder that is not there holds nothing, as pathlib's glob says.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(found),
        Err(e) => return Err(e),
    };
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if name.ends_with(".symbols.json") {
            found.push(entry.path());
        }
    }
    found.sort_by(|a, b| a.file_name().cmp(&b.file_name()));
    Ok(found)
}

/// The place of the value `steps` lead to from the start of a value of
/// type `t`, as a constant expression of iecf's constants (`at`).
fn rel_at(table: &Value, upper: &str, mut t: usize, steps: &[usize]) -> String {
    let mut parts = Vec::new();
    for &step in steps {
        let ty = type_at(table, t);
        if text(key(ty, "kind")) == "array" {
            let element = index(key(ty, "of"));
            parts.push(format!("{step}u * {upper}_TYPE_{element}_SIZE"));
            t = element;
        } else {
            parts.push(format!("{upper}_TYPE_{t}_MEMBER_{step}"));
            t = index(key(member_at(ty, step), "type"));
        }
    }
    if parts.is_empty() {
        "0u".into()
    } else {
        parts.join(" + ")
    }
}

/// One leaf of the glue's table, as the Python's tuple: what makes two
/// variables' leaves the same (and so shared).
#[derive(Clone, Debug, PartialEq, Eq)]
struct PatternRow {
    at: String,
    offset: i64,
    stride: i64,
    size: i64,
    csize: i64,
    conv: &'static str,
    fixed: u8,
    limits: Option<(i128, i128)>,
    type_name: String,
}

/// One variable of the glue's table.
struct GlueVariable {
    at: String,
    offset: i64,
    stride: String,
    count: i64,
    first: usize,
    n: usize,
    region: u8,
    path: String,
}

/// The glue's leaves and variables (iecf_glue.c): each variable where it
/// starts, its leaves - its type's, shared by every variable of the type
/// laid out alike - and an array's count of elements, one element's
/// leaves standing for every element's. An array is counted so only when
/// each element's values lie as the first's, each leaf a stride on
/// (iecf's C lays every element alike; the region, as `place_variable`
/// has it, too - its times after the other values, each a stride of their
/// own): otherwise its leaves are every element's. The values in order
/// are `leaves`' order, the ABI's.
fn variables(table: &Value, upper: &str, leaves: &[&Leaf]) -> (Vec<PatternRow>, Vec<GlueVariable>) {
    let mut rows: Vec<PatternRow> = Vec::new();
    let mut first_of: Vec<(Vec<PatternRow>, usize)> = Vec::new();
    let mut vars = Vec::new();
    let mut i = 0;
    while i < leaves.len() {
        let mut j = i;
        while j < leaves.len() && leaves[j].sym == leaves[i].sym {
            j += 1;
        }
        let group = &leaves[i..j];
        i = j;
        let sym = group[0].sym;
        let t = index(key(symbol_at(table, sym), "type"));
        let ty = type_at(table, t);
        let (mut count, mut stride, mut own, mut skip) = (1i64, "0u".to_owned(), t, 0usize);
        if text(key(ty, "kind")) == "array" {
            let elements: i64 = dims_of(ty)
                .iter()
                .map(|d| {
                    let d = list(d);
                    int(&d[1]) - int(&d[0]) + 1
                })
                .product();
            if elements > 1 {
                let elements_n = elements as usize;
                let n = group.len() / elements_n;
                if n > 0 && n * elements_n == group.len() {
                    let strides: Vec<i64> = (0..n)
                        .map(|q| group[n + q].offset - group[q].offset)
                        .collect();
                    let alike = (0..elements_n).all(|k| {
                        (0..n).all(|q| {
                            let leaf = group[k * n + q];
                            leaf.steps[0] == k
                                && leaf.steps[1..] == group[q].steps[1..]
                                && leaf.offset == group[q].offset + k as i64 * strides[q]
                        })
                    });
                    if alike {
                        let element = index(key(ty, "of"));
                        count = elements;
                        stride = format!("{upper}_TYPE_{element}_SIZE");
                        own = element;
                        skip = 1;
                    }
                }
            }
        }
        let n = group.len() / count as usize;
        let base = group[..n].iter().map(|l| l.offset).min().unwrap_or(0);
        let pattern: Vec<PatternRow> = group[..n]
            .iter()
            .enumerate()
            .map(|(q, leaf)| PatternRow {
                at: rel_at(table, upper, own, &leaf.steps[skip..]),
                offset: leaf.offset - base,
                stride: if count > 1 {
                    group[n + q].offset - leaf.offset
                } else {
                    0
                },
                size: leaf.value.size,
                csize: leaf.value.csize,
                conv: leaf.value.conv,
                fixed: leaf.fixed as u8,
                limits: leaf.value.range,
                type_name: leaf.value.type_name.clone(),
            })
            .collect();
        let first = match first_of.iter().find(|(p, _)| *p == pattern) {
            Some((_, first)) => *first,
            None => {
                let first = rows.len();
                rows.extend(pattern.iter().cloned());
                first_of.push((pattern, first));
                first
            }
        };
        vars.push(GlueVariable {
            at: format!("{upper}_SYM_{sym}"),
            offset: base,
            stride,
            count,
            first,
            n,
            region: group[0].region,
            path: text(key(symbol_at(table, sym), "path")).to_owned(),
        });
    }
    (rows, vars)
}

#[allow(clippy::too_many_arguments)]
fn write_layout(
    gen_dir: &Path,
    table: &Value,
    prefix: &str,
    tasks: &[&IecfTask],
    tick: i64,
    leaves: &[&Leaf],
    retain_size: i64,
    aux_size: i64,
    debug_rows: &[&DebugFile],
) -> std::io::Result<()> {
    let upper = prefix.to_uppercase();
    let (patterns, vars) = variables(table, &upper, leaves);
    let mut rows = Vec::new();
    // A subrange's limits, as its base holds them: a signed one's as the
    // two's complement bits, compared signed.
    let mut ranges: Vec<String> = Vec::new();
    for p in &patterns {
        let mut limit = 0;
        if let Some((lo, hi)) = p.limits {
            let signed = matches!(p.type_name.as_str(), "SINT" | "INT" | "DINT" | "LINT");
            let modulus = 1i128 << 64;
            ranges.push(format!(
                "    {{UINT64_C({}), UINT64_C({}), {}u}}, /* {lo}..{hi} */",
                lo.rem_euclid(modulus),
                hi.rem_euclid(modulus),
                signed as u8
            ));
            limit = ranges.len();
        }
        rows.push(format!(
            "    {{{}, {}u, {}u, {}u, {}u, {}, {}u, {limit}u}},",
            p.at, p.offset, p.stride, p.size, p.csize, p.conv, p.fixed
        ));
    }
    let var_rows: Vec<String> = vars
        .iter()
        .map(|v| {
            format!(
                "    {{{}, {}u, {}, {}u, {}u, {}u, {}u}}, /* {} */",
                v.at, v.offset, v.stride, v.count, v.first, v.n, v.region, v.path
            )
        })
        .collect();
    // The manual mode's steps: step k is the k-th `sfc-step` symbol, and
    // the symbols are these leaves in this order.
    let sfc_steps: Vec<usize> = leaves
        .iter()
        .enumerate()
        .filter(|(_, leaf)| leaf.flags.iter().any(|f| f == "sfc-step"))
        .map(|(k, _)| k)
        .collect();
    let task_rows: Vec<String> = if tasks.is_empty() {
        vec!["0u".into()]
    } else {
        tasks.iter().map(|t| format!("{}u", t.row)).collect()
    };
    let divisors: Vec<String> = if tasks.is_empty() {
        vec![format!("{}u", floor_div(tick, tick))]
    } else {
        tasks
            .iter()
            .map(|t| format!("{}u", floor_div(t.interval_ns, tick)))
            .collect()
    };
    let sizes: BTreeSet<(usize, i64)> = leaves.iter().map(|l| (l.ctype, l.value.csize)).collect();
    let sizes_agree = if sizes.is_empty() {
        "1".to_owned()
    } else {
        sizes
            .iter()
            .map(|(t, c)| format!("{upper}_TYPE_{t}_SIZE == {c}u"))
            .collect::<Vec<_>>()
            .join(" && ")
    };
    let sfc_rows: Vec<String> = if sfc_steps.is_empty() {
        vec!["0u".into()]
    } else {
        sfc_steps.iter().map(|k| format!("{k}u")).collect()
    };
    let debug_file_rows: Vec<String> = if debug_rows.is_empty() {
        vec!["{0u, 0u}".into()]
    } else {
        debug_rows
            .iter()
            .map(|r| format!("{{{}u, {}u}}", r.first_line, r.line_count))
            .collect()
    };

    let mut lines: Vec<String> = vec![
        format!("/* iecf_layout.h - generated by toolchain/iecf_module.py from {prefix}.symbols.json. */"),
        "#ifndef WASMPLC_IECF_LAYOUT_H".into(),
        "#define WASMPLC_IECF_LAYOUT_H".into(),
        format!("#include \"{prefix}.h\""),
        String::new(),
        format!("#define WASMPLC_CTX_T {prefix}_t"),
        format!("#define WASMPLC_INIT {prefix}_init"),
        format!("#define WASMPLC_WARM {prefix}_warm"),
        format!("#define WASMPLC_TASKS {prefix}_tasks"),
        format!("#define WASMPLC_SYMBOLS {prefix}_symbols"),
        format!("#define WASMPLC_TYPES {prefix}_types"),
        format!("#define WASMPLC_POU_NAMES {prefix}_pou_names"),
        format!("#define WASMPLC_I_BYTES {upper}_I_BYTES"),
        format!("#define WASMPLC_Q_BYTES {upper}_Q_BYTES"),
        format!("#define WASMPLC_M_BYTES {upper}_M_BYTES"),
        String::new(),
        "/* The tick: the greatest common divisor of the tasks' intervals,".into(),
        " * Python's among them. The tasks the glue runs, each with its row in".into(),
        " * iecf's table and its divisor of the tick; none, when Python runs".into(),
        " * them all. */".into(),
        format!("#define WASMPLC_TICK_NS UINT64_C({tick})"),
        format!("#define WASMPLC_TASK_COUNT {}u", tasks.len()),
        format!("static const uint32_t WASMPLC_TASK_ROW[] = {{{}}};", task_rows.join(", ")),
        format!("static const uint32_t WASMPLC_DIVISOR[] = {{{}}};", divisors.join(", ")),
        String::new(),
        format!("#define WASMPLC_RETAIN_SIZE {retain_size}u"),
        format!("#define WASMPLC_AUX_SIZE {aux_size}u"),
        format!("#define WASMPLC_LEAF_COUNT {}u", leaves.len()),
        "/* Each leaf: its place in the context from its variable's or element's start".into(),
        " * (iecf's constants), its offset in the region likewise, its stride there from".into(),
        " * one element to the next, size, size in the context, conversion, fixed, limits".into(),
        " * (1 + its row in WASMPLC_RANGES, 0 none). */".into(),
        "static const wasmplc_leaf_t WASMPLC_LEAVES[] = {".into(),
    ];
    if rows.is_empty() {
        lines.push("    {0u, 0u, 0u, 0u, 0u, 0u, 0u, 0u}, /* none */".into());
    } else {
        lines.extend(rows);
    }
    lines.extend([
        "};".to_owned(),
        "/* Each variable: its place in the context, its first value's offset in its region,"
            .into(),
        " * its elements' stride in the context and their count, its leaves (first, how".into(),
        " * many), its region. */".into(),
        format!("#define WASMPLC_VAR_COUNT {}u", vars.len()),
        "static const wasmplc_var_t WASMPLC_VARS[] = {".into(),
    ]);
    if var_rows.is_empty() {
        lines.push("    {0u, 0u, 0u, 0u, 0u, 0u, 0u}, /* none */".into());
    } else {
        lines.extend(var_rows);
    }
    lines.extend([
        "};".to_owned(),
        "/* Each value's size in the context as iecf's C has it: checked as the glue".into(),
        " * is compiled, so a layout from another build of the C fails here. */".into(),
        format!("typedef char wasmplc_sizes_agree[({sizes_agree}) ? 1 : -1];"),
        "/* Each subrange leaf's low and high limits, and whether compared signed. */".into(),
        "static const wasmplc_range_t WASMPLC_RANGES[] = {".into(),
    ]);
    if ranges.is_empty() {
        lines.push("    {0u, 0u, 0u}, /* none */".into());
    } else {
        lines.extend(ranges);
    }
    lines.extend([
        "};".to_owned(),
        String::new(),
        "/* Each chart step's X, as a leaf: wasmplc_sfc_set_step's index. */".into(),
        format!("#define WASMPLC_SFC_STEP_COUNT {}u", sfc_steps.len()),
        format!(
            "static const uint32_t WASMPLC_SFC_STEPS[] = {{{}}};",
            sfc_rows.join(", ")
        ),
        String::new(),
        "/* A debug build: each file a breakpoint can be in, as its first line".into(),
        " * and its line count in the text iecf read. */".into(),
        format!("#define WASMPLC_DBG_FILE_COUNT {}u", debug_rows.len()),
        format!(
            "static const uint32_t WASMPLC_DBG_FILES[][2] = {{{}}};",
            debug_file_rows.join(", ")
        ),
        String::new(),
        "#endif /* WASMPLC_IECF_LAYOUT_H */".into(),
        String::new(),
    ]);
    std::fs::write(gen_dir.join("iecf_layout.h"), lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indices_are_row_major_as_iec_writes_them() {
        let dims: Vec<Value> = serde_json::from_str("[[1, 2], [0, 1]]").unwrap();
        let got: Vec<String> = indices(&dims).into_iter().map(|(_, i)| i).collect();
        assert_eq!(got, ["[1,0]", "[1,1]", "[2,0]", "[2,1]"]);
    }
}
