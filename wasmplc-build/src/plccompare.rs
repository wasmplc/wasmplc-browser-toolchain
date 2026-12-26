//! plccompare - one project, both compilers, compared scan by scan
//! (wasmplc-core/spec/abi-revision.md §11, step 5); ../plccompare.py in
//! Rust, the `wasmplc-compare` command.
//!
//! ```text
//! wasmplc-compare motor.st
//! wasmplc-compare my_project/ --scans 5000 --random 7
//! wasmplc-compare motor.st --stimulus presses.json
//! ```
//!
//! Builds the source once with matiec and once with iecf, runs each module
//! in its own scan engine (crate::plctest - the real runtime, not a second
//! one), gives both the same inputs, and after every scan compares what the
//! two programs hold. It answers one question: does this project behave
//! under iecf as it does under matiec?
//!
//! WHAT IS COMPARED
//! ----------------
//!   * The process image, byte for byte. Both compilers lay I, Q and M out
//!     packed at the IEC addresses (wasmplc-core/spec/abi.md §2a), so the
//!     bytes must be equal - there is nothing to line up.
//!   * Every other variable the two symbol tables both have, under the same
//!     path with the same type, by its value. These live in each module's
//!     own retain and aux regions, at offsets that need not agree, so they
//!     are compared decoded. `--image-only` leaves them out.
//!   * A stop. One program in FAULT and the other running is a difference;
//!     both stopping at the same scan is the same behavior, and ends the
//!     run.
//!
//! What only one table has (a block's inner state matiec shows and iecf
//! does not, a chart's steps the other way round) cannot be compared and is
//! counted, not reported as a difference.
//!
//! A SCAN
//! ------
//! One scan here is one run of the program's fastest task - plctest's tick.
//! The two modules must agree on that interval; if they do not, that is the
//! first difference and the run ends there. The first comparison is after
//! the first scan: before it a matiec module has not yet copied its
//! variables out, so there is nothing of the program to compare.
//!
//! WHAT IS KNOWN TO DIFFER
//! -----------------------
//! iecf follows IEC 61131-3 and the vendors where matiec does not, and a
//! project that leans on one of these will be reported - rightly. They are
//! listed in wasmplc-toolchain/wasmplc-build/IECF.md ("Where a program behaves differently").
//!
//! INPUTS
//! ------
//! Without any, both programs run on a cold start and their own clock,
//! which already exercises timers, counters and charts. `--stimulus` names
//! a JSON file of writes:
//!
//! ```text
//! [{"scan": 0,  "set": {"start": true}},
//!  {"scan": 40, "set": {"start": false, "level": 512}}]
//! ```
//!
//! each applied to both once `scan` scans have run, before the next one (0:
//! before the first). `--random SEED` writes a pseudo-random value to every
//! input (%I) both tables have, before every scan, the same sequence to
//! each program - Python's `random.Random(SEED)`, draw for draw, so a seed
//! names the same run as it did with plccompare.py.
//!
//! A PASS IS ABOUT THESE SCANS
//! ---------------------------
//! Same over N scans with these inputs; nothing about scan N + 1 or other
//! inputs. A difference is conclusive, and is reported with its scan, so
//! `plctest` can be pointed at it.
//!
//! Exit status: 0 the same, 1 different, 2 could not be run. The command
//! line, its texts and argparse's usage and errors are plccompare.py's,
//! with the program named `wasmplc-compare` since 2026-12-18.
//!
//! # Public API
//!
//! - [`COMPILERS`]: `["matiec", "iecf"]`.
//! - [`Difference`] `{scan, what, name, values: (PlcValue, PlcValue),
//!   scans}`; [`Report`] `{names, scans, image_bytes, compared,
//!   differences, notes}` with `same()` and `text()`.
//! - [`CompareOptions`] `{scans, stimulus: Option<Vec<Value>>, seed:
//!   Option<i64>, image_only, keep_going}` (Default: 1000 scans).
//! - [`compare_programs`]`(first: &mut PlcProgram, second: &mut
//!   PlcProgram, names: (&str, &str), &CompareOptions) -> Result<Report,
//!   PlcTestError>`.
//! - [`compare`]`(source: &Path, &BuildOptions, &CompareOptions) ->
//!   Result<Report, PlcTestError>`: built with each compiler (the build
//!   options' `compiler` is set for each; `io_map`/`config` only for a
//!   file).
//! - [`main`]`(argv: &[String], out: &mut dyn Write, err: &mut dyn Write)
//!   -> i32`: the command; `argv` without the program name.
//! - [`PythonRandom`]: Python's `random.Random` (MT19937, seeded from an
//!   int) - `new(seed)`, `random()`, `uniform(a, b)`, `randint(lo, hi)`,
//!   `getrandbits(k)`.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::io::Write;
use std::path::Path;

use indexmap::IndexMap;
use serde_json::Value;
use wasmplc_modkit::python_text::str_repr;

use crate::plctest::{
    decode, region_of, BuildOptions, PlcProgram, PlcTestError, PlcValue, Regions,
};
use crate::project_io::python_json_loads;

/// The two compilers, in the order they are built and named.
pub const COMPILERS: [&str; 2] = ["matiec", "iecf"];

/// What `--random` can make a whole number for: the range it draws from.
fn random_range(kind: &str) -> Option<(i128, i128)> {
    Some(match kind {
        "SINT" => (-128, 127),
        "USINT" | "BYTE" => (0, 255),
        "INT" => (-32768, 32767),
        "UINT" | "WORD" => (0, 65535),
        "DINT" => (-(1 << 31), (1 << 31) - 1),
        "UDINT" | "DWORD" => (0, (1 << 32) - 1),
        "LINT" => (-(1 << 63), (1 << 63) - 1),
        "ULINT" | "LWORD" => (0, (1 << 64) - 1),
        _ => return None,
    })
}

/// One thing the two programs disagree on, at the first scan they do.
/// `scan` 0 is before anything ran: how the two are laid out.
#[derive(Debug, Clone, PartialEq)]
pub struct Difference {
    pub scan: u64,
    /// "image", "value", "stop" or "layout".
    pub what: &'static str,
    pub name: String,
    pub values: (PlcValue, PlcValue),
    /// How many of the compared scans it differed in (image and value).
    pub scans: u64,
}

impl Difference {
    fn new(scan: u64, what: &'static str, name: String, values: (PlcValue, PlcValue)) -> Self {
        Difference {
            scan,
            what,
            name,
            values,
            scans: 1,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Report {
    pub names: (String, String),
    /// Scans run and compared.
    pub scans: u64,
    pub image_bytes: usize,
    /// Variables compared by value, outside the image.
    pub compared: usize,
    pub differences: Vec<Difference>,
    pub notes: Vec<String>,
}

impl Report {
    pub fn same(&self) -> bool {
        self.differences.is_empty()
    }

    pub fn text(&self) -> String {
        let (a, b) = (&self.names.0, &self.names.1);
        let mut lines = vec![format!(
            "{a} against {b}: {}, an image of {}, {}",
            count(self.scans as usize, "scan"),
            count(self.image_bytes, "byte"),
            count(self.compared, "other variable")
        )];
        lines.extend(self.notes.iter().map(|n| format!("  note: {n}")));
        for d in &self.differences {
            let more = if d.scans > 1 {
                format!(" (and in {} more scans)", d.scans - 1)
            } else {
                String::new()
            };
            lines.push(format!(
                "  scan {}: {}: {a} {}, {b} {}{more}",
                d.scan,
                d.name,
                show(&d.values.0),
                show(&d.values.1)
            ));
        }
        if self.same() {
            lines.push("  the same".into());
        } else {
            let n = self.differences.len();
            let first = self.differences.iter().map(|d| d.scan).min().unwrap_or(0);
            lines.push(format!(
                "  different: {n} thing{}, first at scan {first}",
                if n != 1 { "s" } else { "" }
            ));
        }
        lines.join("\n")
    }
}

fn count(n: usize, noun: &str) -> String {
    format!("{n} {noun}{}", if n == 1 { "" } else { "s" })
}

fn show(value: &PlcValue) -> String {
    match value {
        PlcValue::Bool(true) => "TRUE".into(),
        PlcValue::Bool(false) => "FALSE".into(),
        PlcValue::Bytes(bytes) => {
            let hex: String = bytes.iter().map(|b| format!("{b:02X}")).collect();
            format!("16#{hex}")
        }
        PlcValue::Str(text) => format!("'{text}'"),
        other => other.python_str(),
    }
}

/// Equal, and two NaNs are the same value here.
fn equal(x: &PlcValue, y: &PlcValue) -> bool {
    if let (PlcValue::Real(a), PlcValue::Real(b)) = (x, y) {
        if a.is_nan() && b.is_nan() {
            return true;
        }
    }
    x == y
}

fn text_of<'a>(symbol: &'a Value, key: &str) -> &'a str {
    symbol.get(key).and_then(Value::as_str).unwrap_or("")
}

fn offset_of(symbol: &Value) -> usize {
    symbol.get("offset").and_then(Value::as_u64).unwrap_or(0) as usize
}

fn size_of(symbol: &Value) -> usize {
    symbol.get("size").and_then(Value::as_u64).unwrap_or(1) as usize
}

fn flags_of(symbol: &Value) -> Vec<&str> {
    symbol
        .get("flags")
        .and_then(Value::as_array)
        .map(|flags| flags.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default()
}

/// One program of the two: what it is called, its symbols by upper-case
/// full path, and why it stopped.
struct Side<'a> {
    name: String,
    program: &'a mut PlcProgram,
    table: IndexMap<String, Value>,
    fault: Option<String>,
}

impl<'a> Side<'a> {
    fn new(name: &str, program: &'a mut PlcProgram) -> Side<'a> {
        let table = program
            .symbol_table()
            .into_iter()
            .map(|symbol| (text_of(symbol, "path").to_uppercase(), symbol.clone()))
            .collect();
        Side {
            name: name.to_owned(),
            program,
            table,
            fault: None,
        }
    }

    fn scan(&mut self) -> Result<(), PlcTestError> {
        match self.program.tick(1) {
            Err(fault) if fault.is_fault() => {
                self.fault = Some(fault.to_string());
                Ok(())
            }
            other => other,
        }
    }

    fn keys(&self) -> HashSet<&String> {
        self.table.keys().collect()
    }
}

/// For each byte of the image, the variables at it, from either table -
/// what a differing byte is reported as.
fn cover(sides: &[Side; 2]) -> HashMap<usize, Vec<Value>> {
    let mut cover: HashMap<usize, Vec<Value>> = HashMap::new();
    let mut seen = HashSet::new();
    for side in sides {
        for (key, symbol) in &side.table {
            if seen.contains(key) || region_of(symbol) != "pi" {
                continue;
            }
            seen.insert(key.clone());
            let offset = offset_of(symbol);
            for at in offset..offset + size_of(symbol).max(1) {
                cover.entry(at).or_default().push(symbol.clone());
            }
        }
    }
    cover
}

fn plural_notes(n: usize, singular: &str, plural: &str) -> String {
    if n != 1 {
        plural.to_owned()
    } else {
        singular.to_owned()
    }
}

/// The variables to compare by value: in both tables under one path with
/// one type, not both in the image (those are its bytes), and of a type
/// that can be read.
fn shared(
    sides: &mut [Side; 2],
    report: &mut Report,
) -> Result<Vec<(String, Value, Value)>, PlcTestError> {
    let both: BTreeSet<String> = {
        let (a, b) = (sides[0].keys(), sides[1].keys());
        a.intersection(&b).map(|k| (*k).clone()).collect()
    };
    for (side, other) in [(0, 1), (1, 0)] {
        let only = sides[side].keys().difference(&sides[other].keys()).count();
        if only != 0 {
            report.notes.push(format!(
                "{only} variable{} only {} shows {} not compared",
                plural_notes(only, "", "s"),
                sides[side].name,
                plural_notes(only, "is", "are")
            ));
        }
    }
    let regions: [Regions; 2] = [sides[0].program.regions()?, sides[1].program.regions()?];
    let mut out = Vec::new();
    let mut unread = 0;
    for key in both {
        let (sa, sb) = (&sides[0].table[&key], &sides[1].table[&key]);
        if text_of(sa, "type").to_uppercase() != text_of(sb, "type").to_uppercase() {
            report.differences.push(Difference::new(
                0,
                "layout",
                format!("the type of {}", text_of(sa, "path")),
                (
                    PlcValue::Str(text_of(sa, "type").into()),
                    PlcValue::Str(text_of(sb, "type").into()),
                ),
            ));
            continue;
        }
        if region_of(sa) == "pi" && region_of(sb) == "pi" {
            if (offset_of(sa), sa.get("bit").and_then(Value::as_u64))
                != (offset_of(sb), sb.get("bit").and_then(Value::as_u64))
            {
                report.differences.push(Difference::new(
                    0,
                    "layout",
                    format!("where {} is in the image", text_of(sa, "path")),
                    (PlcValue::Str(place(sa)), PlcValue::Str(place(sb))),
                ));
            }
            continue;
        }
        let readable = decode(regions[0].region(region_of(sa)), sa).is_ok()
            && decode(regions[1].region(region_of(sb)), sb).is_ok();
        if !readable {
            unread += 1;
            continue;
        }
        out.push((text_of(sa, "path").to_owned(), sa.clone(), sb.clone()));
    }
    if unread != 0 {
        report.notes.push(format!(
            "{unread} variable{} of a type plctest cannot read {} not compared",
            plural_notes(unread, "", "s"),
            plural_notes(unread, "is", "are")
        ));
    }
    Ok(out)
}

fn place(symbol: &Value) -> String {
    let mut out = format!("byte {}", offset_of(symbol));
    if let Some(bit) = symbol.get("bit").and_then(Value::as_u64) {
        out += &format!(" bit {bit}");
    }
    out
}

/// The inputs `--random` drives: %I variables both tables have, of a type
/// a value can be drawn for.
fn random_inputs(sides: &[Side; 2]) -> Vec<String> {
    let both: BTreeSet<&String> = sides[0]
        .keys()
        .intersection(&sides[1].keys())
        .copied()
        .collect();
    let mut out = Vec::new();
    for key in both {
        let (sa, sb) = (&sides[0].table[key], &sides[1].table[key]);
        let kind = text_of(sa, "type").to_uppercase();
        if !flags_of(sa).contains(&"input") || !flags_of(sb).contains(&"input") {
            continue;
        }
        if region_of(sa) != "pi" || kind != text_of(sb, "type").to_uppercase() {
            continue;
        }
        if kind == "BOOL" || random_range(&kind).is_some() || kind == "REAL" || kind == "LREAL" {
            out.push(text_of(sa, "path").to_owned());
        }
    }
    out
}

fn draw(rng: &mut PythonRandom, kind: &str) -> PlcValue {
    if kind == "BOOL" {
        return PlcValue::Bool(rng.random() < 0.5);
    }
    if kind == "REAL" || kind == "LREAL" {
        return PlcValue::Real(round_to(rng.uniform(-1000.0, 1000.0), 3));
    }
    let (low, high) = random_range(kind).expect("a type --random draws for");
    PlcValue::Int(rng.randint(low, high))
}

/// Python's `round(x, digits)`: the double nearest the correctly rounded
/// decimal.
fn round_to(x: f64, digits: usize) -> f64 {
    format!("{x:.digits$}").parse().unwrap_or(x)
}

/// What a comparison is asked for (the Python's keyword arguments).
#[derive(Clone, Debug)]
pub struct CompareOptions {
    pub scans: u64,
    pub stimulus: Option<Vec<Value>>,
    pub seed: Option<i64>,
    pub image_only: bool,
    pub keep_going: bool,
}

impl Default for CompareOptions {
    fn default() -> CompareOptions {
        CompareOptions {
            scans: 1000,
            stimulus: None,
            seed: None,
            image_only: false,
            keep_going: false,
        }
    }
}

/// A difference seen at `scan`: the first time, kept; again, counted.
fn differ(
    found: &mut IndexMap<(&'static str, String), Difference>,
    scan: u64,
    what: &'static str,
    name: String,
    values: (PlcValue, PlcValue),
) {
    match found.get_mut(&(what, name.clone())) {
        Some(d) => d.scans += 1,
        None => {
            found.insert(
                (what, name.clone()),
                Difference::new(scan, what, name, values),
            );
        }
    }
}

/// Runs two loaded programs side by side for `scans` scans and says where
/// they differ. Stops at the first scan with a difference unless
/// `keep_going`, which runs them all and counts, for each thing, the scans
/// it differed in.
pub fn compare_programs(
    first: &mut PlcProgram,
    second: &mut PlcProgram,
    names: (&str, &str),
    options: &CompareOptions,
) -> Result<Report, PlcTestError> {
    let mut sides = [Side::new(names.0, first), Side::new(names.1, second)];
    let mut report = Report {
        names: (names.0.to_owned(), names.1.to_owned()),
        ..Report::default()
    };
    for side in sides.iter_mut() {
        side.program.reset()?;
    }

    let intervals = (
        sides[0].program.interval_us()?,
        sides[1].program.interval_us()?,
    );
    if intervals.0 != intervals.1 {
        report.differences.push(Difference::new(
            0,
            "layout",
            "the fastest task's interval, in microseconds".into(),
            (PlcValue::from(intervals.0), PlcValue::from(intervals.1)),
        ));
        return Ok(report);
    }
    let sizes = (
        sides[0].program.regions()?.pi.len(),
        sides[1].program.regions()?.pi.len(),
    );
    if sizes.0 != sizes.1 {
        report.differences.push(Difference::new(
            0,
            "layout",
            "the size of the image, in bytes".into(),
            (
                PlcValue::from(sizes.0 as u64),
                PlcValue::from(sizes.1 as u64),
            ),
        ));
        return Ok(report);
    }
    report.image_bytes = sizes.0;
    let shared = if options.image_only {
        Vec::new()
    } else {
        shared(&mut sides, &mut report)?
    };
    report.compared = shared.len();
    if !report.differences.is_empty() {
        return Ok(report);
    }

    let mut writes: HashMap<i64, IndexMap<String, PlcValue>> = HashMap::new();
    for step in options.stimulus.iter().flatten() {
        let scan = match &step["scan"] {
            Value::Bool(b) => i64::from(*b),
            other => other.as_i64().unwrap_or(0),
        };
        let entry = writes.entry(scan).or_default();
        if let Some(set) = step["set"].as_object() {
            for (name, value) in set {
                entry.insert(name.clone(), PlcValue::from_json(value));
            }
        }
    }
    let mut rng = options.seed.map(PythonRandom::new);
    let driven = if rng.is_some() {
        random_inputs(&sides)
    } else {
        Vec::new()
    };
    if rng.is_some() && driven.is_empty() {
        report
            .notes
            .push("--random: the two programs share no input (%I) to drive".into());
    }

    let mut found: IndexMap<(&'static str, String), Difference> = IndexMap::new();
    let cover = cover(&sides);

    for scan in 1..=options.scans {
        if !found.is_empty() && !options.keep_going {
            break;
        }
        let mut todo = writes.get(&(scan as i64 - 1)).cloned().unwrap_or_default();
        if let Some(rng) = rng.as_mut() {
            for path in &driven {
                let kind = text_of(&sides[0].table[&path.to_uppercase()], "type").to_uppercase();
                todo.insert(path.clone(), draw(rng, &kind));
            }
        }
        for (name, value) in &todo {
            for side in sides.iter_mut() {
                side.program.set(name, value.clone())?;
            }
        }
        for side in sides.iter_mut() {
            side.scan()?;
        }
        report.scans = scan;
        if sides[0].fault.is_some() || sides[1].fault.is_some() {
            match (&sides[0].fault, &sides[1].fault) {
                (Some(fa), Some(fb)) => report.notes.push(format!(
                    "both stopped at scan {scan}: {}: {fa}; {}: {fb}",
                    sides[0].name, sides[1].name
                )),
                (fa, fb) => differ(
                    &mut found,
                    scan,
                    "stop",
                    "the program stopped".into(),
                    (
                        PlcValue::Str(fa.clone().unwrap_or_else(|| "running".into())),
                        PlcValue::Str(fb.clone().unwrap_or_else(|| "running".into())),
                    ),
                ),
            }
            break;
        }

        // look: the image byte by byte, then the shared variables by value.
        let snaps = [sides[0].program.regions()?, sides[1].program.regions()?];
        let (pa, pb) = (&snaps[0].pi, &snaps[1].pi);
        let mut told = HashSet::new();
        for at in (0..pa.len()).filter(|&i| pa[i] != pb[i]) {
            let mut named = false;
            for symbol in cover.get(&at).into_iter().flatten() {
                if let Some(bit) = symbol.get("bit").and_then(Value::as_u64) {
                    if ((pa[at] ^ pb[at]) >> bit) & 1 == 0 {
                        continue; // a BOOL beside the bit that differs
                    }
                }
                named = true;
                let path = text_of(symbol, "path").to_owned();
                if told.contains(&path) {
                    continue;
                }
                told.insert(path.clone());
                let values = match (decode(pa, symbol), decode(pb, symbol)) {
                    (Ok(va), Ok(vb)) => (va, vb),
                    _ => {
                        let start = offset_of(symbol);
                        let span = |region: &[u8]| {
                            let end = (start + size_of(symbol)).min(region.len());
                            PlcValue::Bytes(region[start.min(end)..end].to_vec())
                        };
                        (span(pa), span(pb))
                    }
                };
                differ(&mut found, scan, "image", path, values);
            }
            if !named {
                differ(
                    &mut found,
                    scan,
                    "image",
                    format!("image byte {at}"),
                    (PlcValue::Bytes(vec![pa[at]]), PlcValue::Bytes(vec![pb[at]])),
                );
            }
        }
        for (path, sa, sb) in &shared {
            let va = decode(snaps[0].region(region_of(sa)), sa)?;
            let vb = decode(snaps[1].region(region_of(sb)), sb)?;
            if !equal(&va, &vb) {
                differ(&mut found, scan, "value", path.clone(), (va, vb));
            }
        }
    }

    let mut differences: Vec<Difference> = found.into_values().collect();
    differences.sort_by(|x, y| (x.scan, &x.name).cmp(&(y.scan, &y.name)));
    report.differences = differences;
    Ok(report)
}

/// Builds `source` - a file or a project directory, as plctest takes them
/// - with matiec and with iecf, and compares the two.
pub fn compare(
    source: &Path,
    build: &BuildOptions,
    options: &CompareOptions,
) -> Result<Report, PlcTestError> {
    let mut programs = Vec::new();
    for compiler in COMPILERS {
        let mut each = build.clone();
        each.compiler = Some(compiler.to_owned());
        if source.is_dir() {
            each.io_map = None;
            each.config = None;
        }
        programs.push(PlcProgram::build(source, &each)?);
    }
    let (first, second) = programs.split_at_mut(1);
    compare_programs(
        &mut first[0],
        &mut second[0],
        (COMPILERS[0], COMPILERS[1]),
        options,
    )
}

// ---- the command line --------------------------------------------------------------

const USAGE: &str = "usage: wasmplc-compare [-h] [--scans SCANS] [--stimulus STIMULUS]
                       [--random SEED] [--io-map IO_MAP] [--config CONFIG]
                       [--image-only] [--keep-going]
                       source
";

const HELP: &str = "
Build one project with matiec and with iecf and compare them scan by scan.

positional arguments:
  source               an ST/IL file, a graphical document or a project
                       directory

options:
  -h, --help           show this help message and exit
  --scans SCANS        how many scans to run (default 1000)
  --stimulus STIMULUS  a JSON file: [{\"scan\": n, \"set\": {name: value}}, ...]
  --random SEED        write pseudo-random values to every shared input before
                       every scan
  --io-map IO_MAP      io_map.json for a single source file
  --config CONFIG      wasmplc.json for a single source file
  --image-only         compare the process image only, not the other variables
  --keep-going         run every scan and count, instead of stopping at the
                       first difference
";

/// The options argparse knows, and whether each takes a value.
const OPTIONS: [(&str, bool); 8] = [
    ("--help", false),
    ("--scans", true),
    ("--stimulus", true),
    ("--random", true),
    ("--io-map", true),
    ("--config", true),
    ("--image-only", false),
    ("--keep-going", false),
];

#[derive(Default)]
struct Arguments {
    source: Option<String>,
    scans: Option<String>,
    stimulus: Option<String>,
    random: Option<String>,
    io_map: Option<String>,
    config: Option<String>,
    image_only: bool,
    keep_going: bool,
    help: bool,
}

/// argparse's way of failing: the usage, the error, exit 2.
fn usage_error(err: &mut dyn Write, message: &str) -> i32 {
    let _ = writeln!(err, "{USAGE}wasmplc-compare: error: {message}");
    2
}

/// `int(text)` as argparse's `type=int` takes it: surrounding whitespace
/// and `_` between digits.
fn python_int(text: &str) -> Option<i64> {
    let trimmed = text.trim();
    let (sign, digits) = match trimmed.strip_prefix(['-', '+']) {
        Some(rest) => (if trimmed.starts_with('-') { -1 } else { 1 }, rest),
        None => (1, trimmed),
    };
    if digits.is_empty()
        || digits.starts_with('_')
        || digits.ends_with('_')
        || digits.contains("__")
        || !digits.chars().all(|c| c.is_ascii_digit() || c == '_')
    {
        return None;
    }
    digits
        .replace('_', "")
        .parse::<i64>()
        .ok()
        .map(|n| n * sign)
}

fn parse_arguments(argv: &[String]) -> Result<Arguments, String> {
    let mut parsed = Arguments::default();
    let mut extra: Vec<String> = Vec::new();
    let mut i = 0;
    let mut only_positionals = false;
    while i < argv.len() {
        let arg = &argv[i];
        i += 1;
        if only_positionals || !arg.starts_with('-') || arg == "-" {
            if parsed.source.is_none() {
                parsed.source = Some(arg.clone());
            } else {
                extra.push(arg.clone());
            }
            continue;
        }
        if arg == "--" {
            only_positionals = true;
            continue;
        }
        if arg == "-h" {
            parsed.help = true;
            continue;
        }
        let (flag, attached) = match arg.split_once('=') {
            Some((flag, value)) if arg.starts_with("--") => (flag, Some(value.to_owned())),
            _ => (arg.as_str(), None),
        };
        let matches: Vec<(&str, bool)> =
            if let Some(exact) = OPTIONS.iter().find(|(o, _)| *o == flag) {
                vec![*exact]
            } else if flag.starts_with("--") {
                OPTIONS
                    .iter()
                    .filter(|(o, _)| o.starts_with(flag))
                    .copied()
                    .collect()
            } else {
                Vec::new()
            };
        let (option, takes_value) = match matches.as_slice() {
            [one] => *one,
            [] => {
                extra.push(arg.clone());
                continue;
            }
            many => {
                let names: Vec<&str> = many.iter().map(|(o, _)| *o).collect();
                return Err(format!(
                    "ambiguous option: {flag} could match {}",
                    names.join(", ")
                ));
            }
        };
        let value = if takes_value {
            match attached {
                Some(value) => value,
                None => match argv.get(i) {
                    Some(next) if !(next.starts_with('-') && next.len() > 1) => {
                        i += 1;
                        next.clone()
                    }
                    _ => return Err(format!("argument {option}: expected one argument")),
                },
            }
        } else {
            if let Some(value) = attached {
                return Err(format!(
                    "argument {option}: ignored explicit argument {}",
                    str_repr(&value)
                ));
            }
            String::new()
        };
        match option {
            "--help" => parsed.help = true,
            "--scans" => parsed.scans = Some(value),
            "--stimulus" => parsed.stimulus = Some(value),
            "--random" => parsed.random = Some(value),
            "--io-map" => parsed.io_map = Some(value),
            "--config" => parsed.config = Some(value),
            "--image-only" => parsed.image_only = true,
            _ => parsed.keep_going = true,
        }
        if parsed.help {
            return Ok(parsed);
        }
    }
    if parsed.help {
        return Ok(parsed);
    }
    for (name, value) in [("--scans", &parsed.scans), ("--random", &parsed.random)] {
        if let Some(text) = value {
            if python_int(text).is_none() {
                return Err(format!(
                    "argument {name}: invalid int value: {}",
                    str_repr(text)
                ));
            }
        }
    }
    if parsed.source.is_none() {
        return Err("the following arguments are required: source".into());
    }
    if !extra.is_empty() {
        return Err(format!("unrecognized arguments: {}", extra.join(" ")));
    }
    Ok(parsed)
}

/// `str(exc)` of what reading a stimulus step raised in the Python: why it
/// is not `{"scan": n, "set": {...}}`.
fn stimulus_problem(stimulus: &Value) -> Option<String> {
    fn type_name(value: &Value) -> &'static str {
        match value {
            Value::Null => "NoneType",
            Value::Bool(_) => "bool",
            Value::Number(n) if n.is_f64() => "float",
            Value::Number(_) => "int",
            Value::String(_) => "str",
            Value::Array(_) => "list",
            Value::Object(_) => "dict",
        }
    }
    let steps: Vec<Value> = match stimulus {
        Value::Array(items) => items.clone(),
        // Iterating a dict is its keys, a str its characters.
        Value::Object(fields) => fields.keys().map(|k| Value::String(k.clone())).collect(),
        Value::String(text) => text.chars().map(|c| Value::String(c.into())).collect(),
        other => return Some(format!("'{}' object is not iterable", type_name(other))),
    };
    for step in &steps {
        let fields = match step {
            Value::Object(fields) => fields,
            Value::String(_) => return Some("string indices must be integers, not 'str'".into()),
            Value::Array(_) => {
                return Some("list indices must be integers or slices, not str".into())
            }
            other => {
                return Some(format!(
                    "'{}' object is not subscriptable",
                    type_name(other)
                ))
            }
        };
        let Some(scan) = fields.get("scan") else {
            return Some("'scan'".into());
        };
        let scan_is_int =
            matches!(scan, Value::Bool(_)) || matches!(scan, Value::Number(n) if !n.is_f64());
        if !scan_is_int {
            return Some(String::new());
        }
        let Some(set) = fields.get("set") else {
            return Some("'set'".into());
        };
        if !set.is_object() {
            return Some(String::new());
        }
    }
    None
}

/// `str(OSError)`: `[Errno 2] No such file or directory: 'x'`.
fn os_error_text(error: &std::io::Error, path: &str) -> String {
    match error.raw_os_error() {
        Some(code) => {
            let full = error.to_string();
            let strerror = full
                .strip_suffix(&format!(" (os error {code})"))
                .unwrap_or(&full)
                .to_owned();
            format!("[Errno {code}] {strerror}: {}", str_repr(path))
        }
        None => error.to_string(),
    }
}

fn read_stimulus(path: &str) -> Result<Vec<Value>, PlcTestError> {
    let refuse = |why: String| {
        PlcTestError::Harness(format!(
            "{path}: not a list of {{\"scan\": n, \"set\": {{name: value}}}} ({why})"
        ))
    };
    let bytes = std::fs::read(path).map_err(|why| refuse(os_error_text(&why, path)))?;
    let text = String::from_utf8(bytes).map_err(|why| {
        refuse(format!(
            "'utf-8' codec can't decode byte at position {}",
            why.utf8_error().valid_up_to()
        ))
    })?;
    // Path.read_text(): universal newlines.
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let stimulus = python_json_loads(&text).map_err(|why| refuse(why.to_string()))?;
    if let Some(problem) = stimulus_problem(&stimulus) {
        return Err(refuse(problem));
    }
    Ok(match stimulus {
        Value::Array(items) => items,
        // An empty dict or string: nothing to apply, as the Python's loop
        // over it applied nothing.
        _ => Vec::new(),
    })
}

/// The command: `argv` without the program's name. Writes the report to
/// `out`, what went wrong to `err`, and returns the exit status - 0 the
/// same, 1 different, 2 could not be run.
pub fn main(argv: &[String], out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    main_with(argv, &BuildOptions::default(), out, err)
}

/// [`main`] with the builds told `build` (the binary, an environment): what
/// a test gives it.
pub fn main_with(
    argv: &[String],
    build: &BuildOptions,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> i32 {
    let args = match parse_arguments(argv) {
        Ok(args) => args,
        Err(message) => return usage_error(err, &message),
    };
    if args.help {
        let _ = write!(out, "{USAGE}{HELP}");
        return 0;
    }
    let source = args.source.clone().unwrap_or_default();
    let outcome = (|| -> Result<Report, PlcTestError> {
        let scans = args
            .scans
            .as_deref()
            .map_or(1000, |s| python_int(s).unwrap_or(0));
        if scans < 1 {
            return Err(PlcTestError::Harness("--scans needs at least 1".into()));
        }
        let stimulus = match &args.stimulus {
            Some(path) => Some(read_stimulus(path)?),
            None => None,
        };
        let mut options = build.clone();
        options.io_map = args.io_map.clone().map(Into::into);
        options.config = args.config.clone().map(Into::into);
        compare(
            Path::new(&source),
            &options,
            &CompareOptions {
                scans: scans as u64,
                stimulus,
                seed: args.random.as_deref().and_then(python_int),
                image_only: args.image_only,
                keep_going: args.keep_going,
            },
        )
    })();
    match outcome {
        Err(why) => {
            let _ = writeln!(err, "plccompare: {why}");
            2
        }
        Ok(report) => {
            let name = Path::new(&source)
                .file_name()
                .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
            let _ = writeln!(out, "plccompare: {name}");
            let _ = writeln!(out, "{}", report.text());
            if report.same() {
                0
            } else {
                1
            }
        }
    }
}

// ---- Python's random.Random ----------------------------------------------------------

/// Python's `random.Random`: the Mersenne Twister (MT19937), seeded from
/// an int as CPython seeds it, drawing as its `random`, `uniform`,
/// `randint` and `getrandbits` do - so `--random SEED` drives the same
/// values plccompare.py did.
pub struct PythonRandom {
    state: [u32; 624],
    index: usize,
}

impl PythonRandom {
    /// `random.Random(seed)`: the seed's absolute value, in 32-bit words
    /// from the lowest, through `init_by_array`.
    pub fn new(seed: i64) -> PythonRandom {
        let mut magnitude = seed.unsigned_abs();
        let mut key = Vec::new();
        loop {
            key.push(magnitude as u32);
            magnitude >>= 32;
            if magnitude == 0 {
                break;
            }
        }
        let mut rng = PythonRandom {
            state: [0; 624],
            index: 624,
        };
        rng.init_genrand(19_650_218);
        let (mut i, mut j) = (1usize, 0usize);
        for _ in 0..624.max(key.len()) {
            let previous = rng.state[i - 1];
            rng.state[i] = (rng.state[i] ^ (previous ^ (previous >> 30)).wrapping_mul(1_664_525))
                .wrapping_add(key[j])
                .wrapping_add(j as u32);
            i += 1;
            j += 1;
            if i >= 624 {
                rng.state[0] = rng.state[623];
                i = 1;
            }
            if j >= key.len() {
                j = 0;
            }
        }
        for _ in 0..623 {
            let previous = rng.state[i - 1];
            rng.state[i] = (rng.state[i]
                ^ (previous ^ (previous >> 30)).wrapping_mul(1_566_083_941))
            .wrapping_sub(i as u32);
            i += 1;
            if i >= 624 {
                rng.state[0] = rng.state[623];
                i = 1;
            }
        }
        rng.state[0] = 0x8000_0000;
        rng
    }

    fn init_genrand(&mut self, seed: u32) {
        self.state[0] = seed;
        for i in 1..624 {
            let previous = self.state[i - 1];
            self.state[i] = 1_812_433_253u32
                .wrapping_mul(previous ^ (previous >> 30))
                .wrapping_add(i as u32);
        }
        self.index = 624;
    }

    fn next_u32(&mut self) -> u32 {
        const UPPER: u32 = 0x8000_0000;
        const LOWER: u32 = 0x7fff_ffff;
        const MATRIX: u32 = 0x9908_b0df;
        if self.index >= 624 {
            for k in 0..624 {
                let y = (self.state[k] & UPPER) | (self.state[(k + 1) % 624] & LOWER);
                let mut next = self.state[(k + 397) % 624] ^ (y >> 1);
                if y & 1 == 1 {
                    next ^= MATRIX;
                }
                self.state[k] = next;
            }
            self.index = 0;
        }
        let mut y = self.state[self.index];
        self.index += 1;
        y ^= y >> 11;
        y ^= (y << 7) & 0x9d2c_5680;
        y ^= (y << 15) & 0xefc6_0000;
        y ^ (y >> 18)
    }

    /// `random()`: 53 random bits, in [0, 1).
    pub fn random(&mut self) -> f64 {
        let a = self.next_u32() >> 5;
        let b = self.next_u32() >> 6;
        (f64::from(a) * 67_108_864.0 + f64::from(b)) * (1.0 / 9_007_199_254_740_992.0)
    }

    /// `uniform(a, b)`.
    pub fn uniform(&mut self, a: f64, b: f64) -> f64 {
        a + (b - a) * self.random()
    }

    /// `getrandbits(k)`, for k up to 128: 32-bit words from the lowest, the
    /// last one's top bits.
    pub fn getrandbits(&mut self, mut k: u32) -> u128 {
        if k <= 32 {
            return u128::from(self.next_u32() >> (32 - k.max(1))) * u128::from(k > 0);
        }
        let mut out = 0u128;
        let mut shift = 0;
        while k > 0 {
            let mut word = self.next_u32();
            if k < 32 {
                word >>= 32 - k;
            }
            out |= u128::from(word) << shift;
            shift += 32;
            k = k.saturating_sub(32);
        }
        out
    }

    /// `randint(low, high)`: `low + _randbelow(high - low + 1)`, by
    /// rejection on `getrandbits(width.bit_length())`.
    pub fn randint(&mut self, low: i128, high: i128) -> i128 {
        let width = (high - low + 1) as u128;
        let bits = 128 - width.leading_zeros();
        let mut r = self.getrandbits(bits);
        while r >= width {
            r = self.getrandbits(bits);
        }
        low + r as i128
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Values Python 3.12 gave for these calls.
    #[test]
    fn python_random_draws_as_python() {
        let mut rng = PythonRandom::new(11);
        assert_eq!(rng.random(), 0.4523795535098186);
        let mut rng = PythonRandom::new(1);
        assert_eq!(rng.randint(-32768, 32767), -15157);
        let mut rng = PythonRandom::new(7);
        let wide: Vec<i128> = (0..3).map(|_| rng.randint(0, (1 << 64) - 1)).collect();
        assert_eq!(
            wide,
            [
                17485029721327973432,
                12007621696699967246,
                691672907343361484
            ]
        );
        let dint: Vec<i128> = (0..3)
            .map(|_| rng.randint(-(1 << 31), (1 << 31) - 1))
            .collect();
        assert_eq!(dint, [-284989606, -1847456881, -324187610]);
        let real: Vec<f64> = (0..3)
            .map(|_| round_to(rng.uniform(-1000.0, 1000.0), 3))
            .collect();
        assert_eq!(real, [653.704, -752.396, -553.522]);
        let bools: Vec<bool> = (0..4).map(|_| rng.random() < 0.5).collect();
        assert_eq!(bools, [false, false, false, true]);
        assert_eq!(PythonRandom::new(-5).randint(0, 255), 130);
        assert_eq!(PythonRandom::new((1 << 40) + 3).randint(0, 65535), 28807);
    }

    #[test]
    fn rounding_to_three_places_is_pythons() {
        assert_eq!(round_to(-123.4565001, 3), -123.457);
        assert_eq!(round_to(2.0005, 3), 2.001);
    }
}
