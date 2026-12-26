//! matiec_retain - bridges matiec's retain model to
//! wasmplc-core/spec/abi.md §5's. Ported from ../matiec_retain.py.
//!
//! matiec's own retain handling is per-variable: a `VAR RETAIN ... END_VAR`
//! block sets a flag bit on each variable's IEC wrapper (`.flags |=
//! __IEC_RETAIN_FLAG`), but critically `MAIN_init__()` still
//! unconditionally resets `.value` to the IEC default *every time it's
//! called* - the flag is metadata for an external persistence layer to
//! consult, not something matiec itself acts on. That's structurally
//! different from WasmPLC's contiguous retain region with a self-marking
//! magic word (wasmplc-core/spec/abi.md §5), where the caller (scan engine)
//! copies raw bytes across an online swap and `init()` is expected to skip
//! re-initializing when the magic is present.
//!
//! matiec does ship a coarser built-in mechanism for this shape of problem
//! (`iec2c -O b`: `config_backup__`/`config_restore__`), but it snapshots
//! the *entire* POU instance wholesale - retained and non-retained
//! variables alike - which would incorrectly carry non-retained state
//! across a swap (violating IEC semantics a real ST program can depend on,
//! e.g. a first-scan flag that must reset). This module builds the
//! narrower, correct thing instead: a retain_t containing only the
//! VAR-RETAIN-flagged fields across every PROGRAM instance in the
//! CONFIGURATION, with field-by-field restore/backup functions referencing
//! matiec's real (externally-linkable) instance globals directly - no raw
//! memcpy across different struct layouts to keep in sync.
//!
//! v0 scope: single RESOURCE (wasmplc-core/spec/abi.md §3's stated v0
//! assumption, "one cyclic task per module" implies one RESOURCE) -
//! multiple PROGRAM instances within it (multiple TASKs at different
//! rates) are supported, each instance's retain fields bridged
//! independently.
//!
//! Public API:
//! - `pub const MAX_RETAINED_VALUES: usize`
//! - `pub fn parse_programs_section(variables_csv: &Path) -> io::Result<IndexMap<String, String>>`
//! - `pub struct Declaration { pou: (String, String), outer: (String,
//!   String), name, block, qualifiers: Vec<String>, type_text, line }` -
//!   the Python's dicts of `_declarations` (`type` is `type_text`).
//! - `pub fn declarations(source: &str) -> Vec<Declaration>` (the Python's
//!   `_declarations`, which matiec_aux shares)
//! - `pub fn dropped_retain_aggregates(source: &str, variables_csv: &Path) -> io::Result<Vec<Declaration>>`
//! - `pub struct ElementField { path, c_name, iec_type, access,
//!   extern_declaration: Option<String>, owner: Option<String>, of: Field }`
//!   — one element of an array or structure (the Python's dicts of
//!   `aggregate_elements`: `extern_declaration` is its `extern`, `of` is
//!   `{path, type}`)
//! - `pub fn aggregate_elements(source: &str, gen_dir: &Path, declarations: &[Declaration])
//!   -> Result<Vec<(Declaration, Vec<ElementField>, Option<String>)>, GenerateError>`
//! - `pub fn retained_aggregate_fields(source: &str, gen_dir: &Path)
//!   -> Result<(Vec<ElementField>, Vec<(usize, String)>), GenerateError>`
//! - `pub fn extract_retain_fields(variables_csv: &Path) -> io::Result<Vec<Field>>`
//!   — `{path, c_name, type}` maps
//! - `pub fn owning_program(field_path: &str, program_paths: &[&str]) -> Result<String, SpecError>`
//!   (the Python's `_owning_program`, which matiec_aux shares)
//! - `pub fn generate_retain_bridge(gen_dir: &Path, extra_fields: &[Field],
//!   aggregate_fields: &[ElementField]) -> Result<(Vec<Field>, u64), GenerateError>`
//!   — an empty slice is the Python's `None`.
//!
//! Errors: the Python's SpecError is `GenerateError::Spec`, an unreadable
//! or unwritable file `GenerateError::Io`.

use std::path::Path;
use std::sync::LazyLock;

use indexmap::IndexMap;
use regex::Regex;
use serde_json::Value;
use wasmplc_modkit::gen_layout::{
    build_retain_layout, c_field, iec_type, offset_asserts, write_function, Field, GenerateError,
    SpecError,
};

use crate::matiec_symbols::files_with_extension;
use crate::matiec_values::{
    copy_in, copy_out, is_python_space, match_at, python_int, python_regex, read_text,
    split_whitespace, splitlines, strip, INCLUDE as VALUES_INCLUDE,
};
use crate::project_io::mask_st;

/// VARIABLES.csv's `// Programs` section: every PROGRAM instance path,
/// listed directly (`idx;path;pou_type;`) - {instance_path: pou_type}.
///
/// The one reliable way to tell a PROGRAM instance - a C global,
/// `RES0__P0` - from a function block instance, which is a MEMBER of one
/// (`RES0__P0.T`). Telling them apart by path depth is what made the
/// retain bridge address a TON inside a program as a global `P0__T` that
/// does not exist, so RETAIN on any function block failed to link
/// (2026-10-22). Shared with matiec_aux, which needs the same distinction.
pub fn parse_programs_section(variables_csv: &Path) -> std::io::Result<IndexMap<String, String>> {
    let mut programs = IndexMap::new();
    let mut in_section = false;
    for line in splitlines(&read_text(variables_csv)?) {
        let line = strip(line);
        if line == "// Programs" {
            in_section = true;
            continue;
        }
        if line.starts_with("//") {
            in_section = false;
            continue;
        }
        if in_section && !line.is_empty() {
            let parts: Vec<&str> = line.split(';').collect();
            if parts.len() >= 3 && !parts[1].is_empty() {
                programs.insert(parts[1].to_owned(), parts[2].to_owned());
            }
        }
    }
    Ok(programs)
}

/// The words that open and close what a RETAIN declaration can sit in.
/// `PROGRAM x WITH task : Main;` inside a RESOURCE is an instance, not a
/// POU, and is told apart by where it stands.
static BLOCK_WORDS: LazyLock<Regex> = LazyLock::new(|| {
    python_regex(
        r"(?i)\b(PROGRAM|FUNCTION_BLOCK|FUNCTION|CONFIGURATION|RESOURCE|END_PROGRAM|END_FUNCTION_BLOCK|END_FUNCTION|END_CONFIGURATION|END_RESOURCE|VAR(?:_GLOBAL|_INPUT|_OUTPUT|_IN_OUT|_EXTERNAL|_TEMP|_ACCESS|_CONFIG)?|END_VAR)\b",
    )
});
static QUALIFIERS: LazyLock<Regex> =
    LazyLock::new(|| python_regex(r"(?i)\s*\b(RETAIN|NON_RETAIN|PERSISTENT|CONSTANT)\b"));
static NAME: LazyLock<Regex> = LazyLock::new(|| python_regex(r"[A-Za-z_]\w*"));
static SPACED_NAME: LazyLock<Regex> = LazyLock::new(|| python_regex(r"\s*([A-Za-z_]\w*)"));
static END_VAR: LazyLock<Regex> = LazyLock::new(|| python_regex(r"(?i)\bEND_VAR\b"));
static AT_WORD: LazyLock<Regex> = LazyLock::new(|| python_regex(r"(?i)\bAT\b"));

/// Python's `str.upper()`.
fn upper(text: &str) -> String {
    text.to_uppercase()
}

/// Where `re.search(r":(?!=)", text)` matches: the first colon not
/// followed by `=`.
fn declaration_colon(text: &str) -> Option<usize> {
    text.match_indices(':')
        .map(|(i, _)| i)
        .find(|&i| text.as_bytes().get(i + 1) != Some(&b'='))
}

/// `re.split(pattern, text)[0]` for a plain `pattern`: the text up to its
/// first occurrence.
fn before<'t>(text: &'t str, pattern: &str) -> &'t str {
    text.find(pattern).map_or(text, |i| &text[..i])
}

/// A name declared in a VAR block.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Declaration {
    /// (kind, NAME) of the POU it belongs to: `("PROGRAM", "MAIN")`.
    pub pou: (String, String),
    /// (kind, NAME) of the outermost POU around it.
    pub outer: (String, String),
    pub name: String,
    /// `VAR`, `VAR_INPUT`, ...
    pub block: String,
    pub qualifiers: Vec<String>,
    /// Its declared type as written, whitespace collapsed (the Python's
    /// `type`).
    pub type_text: String,
    pub line: usize,
}

/// Every name declared in a VAR block of `source` - the text matiec is
/// handed - with the POU it belongs to, the block (`VAR`, `VAR_INPUT`...)
/// and its qualifiers, its declared type as written and its line. Comments
/// and strings are masked first (project_io's mask_st), so a commented-out
/// block never counts.
pub fn declarations(source: &str) -> Vec<Declaration> {
    // mask_st keeps every byte offset, so offsets into the masked text are
    // offsets into `source`, which the line numbers are counted in.
    let masked = mask_st(source);
    let newlines: Vec<usize> = source.match_indices('\n').map(|(i, _)| i).collect();
    let line_of = |offset: usize| newlines.partition_point(|&n| n < offset) + 1;
    let mut stack: Vec<(String, String)> = Vec::new(); // (kind, name) of the open POUs
    let mut out = Vec::new();
    let mut pos = 0;
    loop {
        let Some(m) = BLOCK_WORDS.captures_at(&masked, pos) else {
            return out;
        };
        let word = upper(&m[1]);
        pos = m.get(0).expect("the match").end();
        if word.starts_with("END_") && word != "END_VAR" {
            if stack.last().is_some_and(|(kind, _)| *kind == word[4..]) {
                stack.pop();
            }
            continue;
        }
        if matches!(
            word.as_str(),
            "PROGRAM" | "FUNCTION_BLOCK" | "FUNCTION" | "CONFIGURATION" | "RESOURCE"
        ) {
            if word == "PROGRAM"
                && stack
                    .last()
                    .is_some_and(|(kind, _)| kind == "RESOURCE" || kind == "CONFIGURATION")
            {
                continue; // an instance: `PROGRAM inst WITH task : Main;`
            }
            let name = match_at(&SPACED_NAME, &masked, pos)
                .map_or_else(|| "?".to_owned(), |n| upper(&n[1]));
            stack.push((word, name));
            continue;
        }
        if !word.starts_with("VAR") || stack.is_empty() {
            continue;
        }
        let block = word;
        // A VAR block: its qualifiers, then its declarations up to END_VAR.
        let mut qualifiers = Vec::new();
        while let Some(q) = match_at(&QUALIFIERS, &masked, pos) {
            qualifiers.push(upper(&q[1]));
            pos = q.get(0).expect("the match").end();
        }
        let Some(end) = END_VAR.find(&masked[pos..]) else {
            return out;
        };
        let (body_start, body_end) = (pos, pos + end.start());
        pos += end.end();
        let mut at = body_start;
        for declaration in masked[body_start..body_end].split(';') {
            if let Some(colon) = declaration_colon(declaration) {
                let names_part = &declaration[..colon];
                let names_part = AT_WORD
                    .find(names_part)
                    .map_or(names_part, |at_word| &names_part[..at_word.start()]);
                let type_text = strip(before(&declaration[colon + 1..], ":="));
                let type_text = split_whitespace(type_text).collect::<Vec<_>>().join(" ");
                let top = stack.last().expect("an open POU").clone();
                for name in NAME.find_iter(names_part) {
                    out.push(Declaration {
                        pou: top.clone(),
                        outer: stack[0].clone(),
                        name: upper(name.as_str()),
                        block: block.clone(),
                        qualifiers: qualifiers.clone(),
                        type_text: type_text.clone(),
                        line: line_of(at + name.start()),
                    });
                }
            }
            at += declaration.len() + 1;
        }
    }
}

/// The declarations in RETAIN blocks.
fn retained_declarations(source: &str) -> Vec<Declaration> {
    declarations(source)
        .into_iter()
        .filter(|d| d.qualifiers.iter().any(|q| q == "RETAIN"))
        .collect()
}

/// The RETAIN declarations matiec did not list - which are exactly its
/// ARRAYs and STRUCTs (TODO.md "A RETAIN ARRAY OR STRUCT IS DROPPED
/// SILENTLY"). matiec writes a variable to VARIABLES.csv, and marks it
/// retained, only when it is elementary; an aggregate works in the C it
/// generates but loses RETAIN there too, so nothing downstream - symbols,
/// the retain region, the build's own warning - ever learns of it.
///
/// Found by difference rather than by reading types: what the text
/// declares RETAIN, against what matiec listed under each instance of the
/// POU that declares it. A POU nobody instantiates is not judged - none of
/// its variables are listed, aggregate or not.
pub fn dropped_retain_aggregates(
    source: &str,
    variables_csv: &Path,
) -> std::io::Result<Vec<Declaration>> {
    unlisted(&retained_declarations(source), variables_csv)
}

/// Those of `declarations` that matiec listed under no instance of the
/// POU declaring them - see dropped_retain_aggregates.
fn unlisted(
    declarations: &[Declaration],
    variables_csv: &Path,
) -> std::io::Result<Vec<Declaration>> {
    let mut instances: IndexMap<String, Vec<String>> = IndexMap::new();
    let mut paths = std::collections::HashSet::new();
    let mut section: Option<String> = None;
    for line in splitlines(&read_text(variables_csv)?) {
        let s = strip(line);
        if s.starts_with("//") {
            section = Some(s.to_owned());
            continue;
        }
        let parts: Vec<&str> = s.split(';').collect();
        if parts.len() < 3 {
            continue;
        }
        if section
            .as_deref()
            .is_some_and(|s| s.starts_with("// Programs"))
        {
            instances
                .entry(upper(parts[2]))
                .or_default()
                .push(upper(parts[1]));
            continue;
        }
        if parts.len() >= 5 {
            paths.insert(upper(parts[2]));
            if parts[1] == "FB" {
                instances
                    .entry(upper(parts[4]))
                    .or_default()
                    .push(upper(parts[2]));
            }
        }
    }

    let mut dropped = Vec::new();
    for d in declarations {
        let (kind, pou) = (&d.pou.0, &d.pou.1);
        let owners: Vec<String> = match kind.as_str() {
            "PROGRAM" | "FUNCTION_BLOCK" => match instances.get(pou) {
                Some(owners) if !owners.is_empty() => owners.clone(),
                _ => continue,
            },
            "CONFIGURATION" => vec![pou.clone()],
            "RESOURCE" => vec![format!("{}.{pou}", d.outer.1)],
            _ => continue,
        };
        if !owners
            .iter()
            .any(|o| paths.contains(&format!("{o}.{}", d.name)))
        {
            dropped.push(d.clone());
        }
    }
    Ok(dropped)
}

// --- RETAIN arrays and structures, kept element by element ----------------
//
// matiec lists no aggregate in VARIABLES.csv and drops its RETAIN in the C
// (dropped_retain_aggregates above), so the build reads them itself: the
// declared type off the program text, resolved through its TYPE blocks,
// and expanded into ELEMENTS - `ARR[0]`, `ARR[1,2]`, `P.INN.A` - each an
// ordinary elementary retained symbol with its own place in the retain
// region and its own C path into matiec's data (`RES0__P0.ARR.value.table
// [0]`). Everything downstream then handles them as it handles scalars:
// the Linux runtime migrates them by path and type, a controller's layout
// identity covers them, and they can be watched and written by path.

/// What one runtime carries across an online change (wasmplc-runtime-linux/
/// scan_engine.c MAX_RETAIN_VARS): more retained values than this are
/// refused at load, so the build says so first, by name.
pub const MAX_RETAINED_VALUES: usize = 512;

/// `[\s;]*([A-Za-z_]\w*)\s*:(?!=)\s*`, without the lookahead Rust's regex
/// has not: [`type_head_at`] checks what follows the colon.
static TYPE_HEAD: LazyLock<Regex> = LazyLock::new(|| python_regex(r"[\s;]*([A-Za-z_]\w*)\s*:"));
static TYPE_BLOCK: LazyLock<Regex> =
    LazyLock::new(|| python_regex(r"(?is)\bTYPE\b(.*?)\bEND_TYPE\b"));
static STRUCT_START: LazyLock<Regex> = LazyLock::new(|| python_regex(r"(?i)^STRUCT\b"));
static STRUCT_WORDS: LazyLock<Regex> =
    LazyLock::new(|| python_regex(r"(?i)\b(END_STRUCT|STRUCT)\b"));
static STRUCT_WORD: LazyLock<Regex> = LazyLock::new(|| python_regex(r"(?i)\bSTRUCT\b"));
static STRUCT_ENDS: LazyLock<Regex> =
    LazyLock::new(|| python_regex(r"(?i)^STRUCT\b|\bEND_STRUCT$"));
// The bounds are ASCII digits where the Python's `\d` also took other
// scripts' digits: matiec refuses those before this runs.
static ARRAY_TYPE: LazyLock<Regex> =
    LazyLock::new(|| python_regex(r"(?i)^ARRAY\s*\[(.*?)\]\s*OF\s+(.*)$"));
static ARRAY_BOUNDS: LazyLock<Regex> =
    LazyLock::new(|| python_regex(r"^\s*(-?[0-9]+)\s*\.\.\s*(-?[0-9]+)\s*$"));

/// `_TYPE_HEAD.match(body, i)`: (the name, where the type text begins).
fn type_head_at(body: &str, i: usize) -> Option<(String, usize)> {
    let m = match_at(&TYPE_HEAD, body, i)?;
    let after_colon = m.get(0).expect("the match").end();
    if body.as_bytes().get(after_colon) == Some(&b'=') {
        return None;
    }
    let rest = &body[after_colon..];
    let spaces = rest.len() - rest.trim_start_matches(is_python_space).len();
    Some((upper(&m[1]), after_colon + spaces))
}

/// {NAME: definition text} for every TYPE ... END_TYPE declaration, a
/// STRUCT kept whole up to its END_STRUCT.
fn type_declarations(masked: &str) -> IndexMap<String, String> {
    let mut types = IndexMap::new();
    for block in TYPE_BLOCK.captures_iter(masked) {
        let body = block.get(1).expect("group 1").as_str();
        let mut i = 0;
        while let Some((name, start)) = type_head_at(body, i) {
            i = start;
            let j = if STRUCT_START.is_match(&body[i..]) {
                let mut depth: i64 = 0;
                let mut j = body.len();
                for t in STRUCT_WORDS.captures_iter(&body[i..]) {
                    depth += if upper(&t[1]) == "STRUCT" { 1 } else { -1 };
                    if depth == 0 {
                        j = i + t.get(0).expect("the match").end();
                        break;
                    }
                }
                j
            } else {
                body[i..].find(';').map_or(body.len(), |k| i + k)
            };
            types.insert(name, body[i..j].to_owned());
            i = j;
        }
    }
    types
}

/// A declared type, resolved.
#[derive(Clone, Debug, PartialEq, Eq)]
enum TypeNode {
    /// An elementary IEC type.
    Elementary(String),
    /// Its dimensions' (low, high) bounds, and its element.
    Array(Vec<(i128, i128)>, Box<TypeNode>),
    /// Its (MEMBER, type) in order.
    Struct(Vec<(String, TypeNode)>),
}

/// A type the retain region has no elements for - said in words (the
/// Python's `_Unsupported`).
struct Unsupported(String);

/// A declared type as a [`TypeNode`]; [`Unsupported`] otherwise.
fn resolve(
    text: &str,
    types: &IndexMap<String, String>,
    seen: &[String],
) -> Result<TypeNode, Unsupported> {
    let t = split_whitespace(text).collect::<Vec<_>>().join(" ");
    if let Some(m) = ARRAY_TYPE.captures(&t) {
        let mut dims = Vec::new();
        for part in m[1].split(',') {
            let bounds = ARRAY_BOUNDS
                .captures(part)
                .and_then(|b| Some((python_int(&b[1])?, python_int(&b[2])?)));
            let Some(bounds) = bounds else {
                return Err(Unsupported(format!(
                    "array bounds {} that are not plain numbers",
                    wasmplc_modkit::python_text::str_repr(strip(part))
                )));
            };
            dims.push(bounds);
        }
        return Ok(TypeNode::Array(
            dims,
            Box::new(resolve(&m[2], types, seen)?),
        ));
    }
    if STRUCT_START.is_match(&t) {
        let inner = STRUCT_ENDS.replace_all(&t, "");
        let inner = strip(&inner);
        if STRUCT_WORD.is_match(inner) {
            return Err(Unsupported(
                "a structure declared inside a structure - give it a TYPE of its own".into(),
            ));
        }
        let mut members = Vec::new();
        for declaration in inner.split(';') {
            let Some(colon) = declaration_colon(declaration) else {
                continue;
            };
            let node = resolve(before(&declaration[colon + 1..], ":="), types, seen)?;
            for name in NAME.find_iter(&declaration[..colon]) {
                members.push((upper(name.as_str()), node.clone()));
            }
        }
        return Ok(TypeNode::Struct(members));
    }
    if t.starts_with('(') {
        return Err(Unsupported("an enumeration".into()));
    }
    let word = NAME
        .find(&t)
        .filter(|nm| nm.start() == 0)
        .map_or_else(String::new, |nm| upper(nm.as_str()));
    if iec_type(&word).is_some() {
        return Ok(TypeNode::Elementary(word)); // a subrange, `INT (0..100)`, keeps its base type
    }
    if let Some(definition) = types.get(&word) {
        if !seen.contains(&word) {
            let mut deeper = seen.to_vec();
            deeper.push(word.clone());
            return resolve(definition, types, &deeper);
        }
    }
    let named = if word.is_empty() {
        t.as_str()
    } else {
        word.as_str()
    };
    Err(Unsupported(format!(
        "{named} - a function block or a type this build cannot see"
    )))
}

/// (IEC suffix, C suffix, IEC type) for every elementary value in `node` -
/// `[1,2]` / `.table[0][2]`, `.INN.A` / `.INN.A`. matiec indexes its C
/// tables from 0, whatever the declared lower bound.
fn leaves(node: &TypeNode) -> Vec<(String, String, String)> {
    match node {
        TypeNode::Elementary(iec) => vec![(String::new(), String::new(), iec.clone())],
        TypeNode::Array(dims, element) => {
            let inner = leaves(element);
            let mut out = Vec::new();
            // itertools.product: the last dimension turns fastest.
            if dims.iter().any(|&(lo, hi)| hi < lo) {
                return out;
            }
            let mut index: Vec<i128> = dims.iter().map(|&(lo, _)| lo).collect();
            loop {
                let iec = format!(
                    "[{}]",
                    index
                        .iter()
                        .map(i128::to_string)
                        .collect::<Vec<_>>()
                        .join(",")
                );
                let c = format!(
                    ".table{}",
                    index
                        .iter()
                        .zip(dims)
                        .map(|(i, (lo, _))| format!("[{}]", i - lo))
                        .collect::<String>()
                );
                for (s_iec, s_c, iec_type) in &inner {
                    out.push((
                        format!("{iec}{s_iec}"),
                        format!("{c}{s_c}"),
                        iec_type.clone(),
                    ));
                }
                // The next index, odometer-wise.
                let mut d = dims.len();
                loop {
                    if d == 0 {
                        return out;
                    }
                    d -= 1;
                    if index[d] < dims[d].1 {
                        index[d] += 1;
                        break;
                    }
                    index[d] = dims[d].0;
                }
            }
        }
        TypeNode::Struct(members) => {
            let mut out = Vec::new();
            for (member, sub) in members {
                for (s_iec, s_c, iec_type) in leaves(sub) {
                    out.push((
                        format!(".{member}{s_iec}"),
                        format!(".{member}{s_c}"),
                        iec_type,
                    ));
                }
            }
            out
        }
    }
}

/// `[1,-2]` -> `__1_m2`, `.INN.A` -> `__INN__A`: a C identifier piece.
fn c_suffix(iec: &str) -> String {
    iec.replace('[', "__")
        .replace(']', "")
        .replace(',', "_")
        .replace('-', "m")
        .replace('.', "__")
}

/// A declaration [`aggregate_elements`] looked at: its elements, or why
/// it has none.
pub type ExpandedDeclaration = (Declaration, Vec<ElementField>, Option<String>);

/// One element of an array or structure, with its own C access path.
#[derive(Clone, Debug, PartialEq)]
pub struct ElementField {
    pub path: String,
    pub c_name: String,
    pub iec_type: String,
    /// The C lvalue that holds its value.
    pub access: String,
    /// A CONFIGURATION global's: the extern naming matiec's own C type for
    /// the whole aggregate (Config*.h), when matiec declared one.
    pub extern_declaration: Option<String>,
    /// An instance's: the instance path it is in.
    pub owner: Option<String>,
    /// `{path, type}`: the array or structure it is an element of, the
    /// type as declared.
    pub of: Field,
}

impl ElementField {
    /// As the Python's dict: `{path, c_name, type, access, extern, of}`
    /// for a global's, `{path, c_name, type, access, owner, of}` for an
    /// instance's.
    pub fn as_field(&self) -> Field {
        let mut f = Field::new();
        f.insert("path".into(), Value::from(self.path.as_str()));
        f.insert("c_name".into(), Value::from(self.c_name.as_str()));
        f.insert("type".into(), Value::from(self.iec_type.as_str()));
        f.insert("access".into(), Value::from(self.access.as_str()));
        match &self.owner {
            Some(owner) => {
                f.insert("owner".into(), Value::from(owner.as_str()));
            }
            None => {
                f.insert(
                    "extern".into(),
                    self.extern_declaration
                        .as_deref()
                        .map_or(Value::Null, Value::from),
                );
            }
        }
        f.insert("of".into(), Value::Object(self.of.clone()));
        f
    }
}

/// The arrays and structures among `declarations` that matiec did not
/// list, each expanded: (declaration, fields, None) - one field per
/// element per instance, with its path, C name, type and C access path,
/// and `of`: the array or structure it is an element of ({path, type}, the
/// type as declared), which the Workbench folds its elements under - or
/// (declaration, [], why) for a type with no elements to give. Shared by
/// the retain region (retained_aggregate_fields) and the aux one
/// (matiec_aux), which differ only in which declarations they ask about
/// and what they do with a refusal.
pub fn aggregate_elements(
    source: &str,
    gen_dir: &Path,
    declarations: &[Declaration],
) -> Result<Vec<ExpandedDeclaration>, GenerateError> {
    let variables_csv = gen_dir.join("VARIABLES.csv");
    let programs = parse_programs_section(&variables_csv)?;
    let program_paths: Vec<&str> = programs.keys().map(String::as_str).collect();
    let mut fb_rows: IndexMap<String, String> = IndexMap::new();
    for line in splitlines(&read_text(&variables_csv)?) {
        let parts: Vec<&str> = strip(line).split(';').collect();
        if parts.len() >= 5 && parts[1] == "FB" && !programs.contains_key(parts[2]) {
            fb_rows.insert(parts[2].to_owned(), parts[4].to_owned());
        }
    }
    let mut header_texts = Vec::new();
    for header in files_with_extension(gen_dir, "h")? {
        header_texts.push(read_text(&header)?);
    }
    let headers = header_texts.join("\n");
    let types = type_declarations(&mask_st(source));

    let mut out = Vec::new();
    for d in unlisted(declarations, &variables_csv)? {
        let name = d.name.clone();
        let node = match resolve(&d.type_text, &types, &[]) {
            Ok(node) => node,
            Err(Unsupported(why)) => {
                out.push((d, Vec::new(), Some(why)));
                continue;
            }
        };
        let (kind, pou) = (d.pou.0.clone(), d.pou.1.clone());
        let mut of = Field::new();
        let mut fields = Vec::new();
        if kind == "CONFIGURATION" {
            let global = format!("{pou}__{name}");
            let prototype =
                python_regex(&format!(r"__DECLARE_GLOBAL_PROTOTYPE\((\w+),\s*{name}\)"));
            let extern_declaration = prototype
                .captures(&headers)
                .map(|p| format!("extern __IEC_{}_t {global};", &p[1]));
            of.insert("path".into(), Value::from(format!("{pou}.{name}")));
            of.insert("type".into(), Value::from(d.type_text.as_str()));
            for (iec, c, iec_type) in leaves(&node) {
                fields.push(ElementField {
                    path: format!("{pou}.{name}{iec}"),
                    c_name: format!("{global}{}", c_suffix(&iec)),
                    iec_type,
                    access: format!("{global}.value{c}"),
                    extern_declaration: extern_declaration.clone(),
                    owner: None,
                    of: of.clone(),
                });
            }
            out.push((d, fields, None));
            continue;
        }
        let owners: Vec<String> = match kind.as_str() {
            "PROGRAM" => programs
                .iter()
                .filter(|(_, t)| upper(t) == pou)
                .map(|(p, _)| p.clone())
                .collect(),
            "FUNCTION_BLOCK" => fb_rows
                .iter()
                .filter(|(_, t)| upper(t) == pou)
                .map(|(p, _)| p.clone())
                .collect(),
            _ => {
                let why = format!(
                    "a place this build cannot reach - a {}",
                    kind.to_lowercase()
                );
                out.push((d, Vec::new(), Some(why)));
                continue;
            }
        };
        for instance_path in owners {
            let owner = if programs.contains_key(&instance_path) {
                instance_path.clone()
            } else {
                owning_program(&instance_path, &program_paths)?
            };
            let rest = instance_path.get(owner.len() + 1..).unwrap_or_default();
            let (resource, instance) = last_two_segments(&owner);
            let base = format!(
                "{resource}__{instance}.{}{name}.value",
                if rest.is_empty() {
                    String::new()
                } else {
                    format!("{rest}.")
                }
            );
            let prefix = format!(
                "{instance}__{}{name}",
                if rest.is_empty() {
                    String::new()
                } else {
                    format!("{}__", rest.replace('.', "__"))
                }
            );
            let mut of = Field::new();
            of.insert(
                "path".into(),
                Value::from(format!("{instance_path}.{name}")),
            );
            of.insert("type".into(), Value::from(d.type_text.as_str()));
            for (iec, c, iec_type) in leaves(&node) {
                fields.push(ElementField {
                    path: format!("{instance_path}.{name}{iec}"),
                    c_name: format!("{prefix}{}", c_suffix(&iec)),
                    iec_type,
                    access: format!("{base}{c}"),
                    extern_declaration: None,
                    owner: Some(instance_path.clone()),
                    of: of.clone(),
                });
            }
        }
        out.push((d, fields, None));
    }
    Ok(out)
}

/// `resource, instance = path.split(".")[-2:]`.
pub(crate) fn last_two_segments(path: &str) -> (&str, &str) {
    let mut segments = path.rsplit('.');
    let instance = segments.next().unwrap_or_default();
    let resource = segments
        .next()
        .expect("an instance path of at least two names, as matiec writes them");
    (resource, instance)
}

/// The elements to keep, and the (line, sentence) of each declaration that
/// cannot be kept.
pub type RetainedAggregates = (Vec<ElementField>, Vec<(usize, String)>);

/// The RETAIN arrays and structures matiec dropped, as retain fields - one
/// per element per instance, each with its C access path - and the
/// declarations that cannot be kept, as (line, sentence). See the comment
/// above.
pub fn retained_aggregate_fields(
    source: &str,
    gen_dir: &Path,
) -> Result<RetainedAggregates, GenerateError> {
    let mut fields = Vec::new();
    let mut errors = Vec::new();
    for (d, elements, why) in aggregate_elements(source, gen_dir, &retained_declarations(source))? {
        let why = why.or_else(|| {
            (elements.len() > MAX_RETAINED_VALUES).then(|| {
                format!(
                    "{} values, past the {MAX_RETAINED_VALUES} a runtime carries \
                     across an online change",
                    elements.len()
                )
            })
        });
        if let Some(why) = why {
            errors.push((
                d.line,
                format!(
                    "{}: a RETAIN {} cannot be kept - it holds {why} \
                     (wasmplc-core/spec/abi.md §6). Remove RETAIN from it, or keep the \
                     values in a type that can be kept",
                    d.name, d.type_text
                ),
            ));
            continue;
        }
        fields.extend(elements);
    }
    Ok((fields, errors))
}

/// VAR-kind entries with the trailing retain flag set to 1, as `{path,
/// c_name, type}`.
pub fn extract_retain_fields(variables_csv: &Path) -> std::io::Result<Vec<Field>> {
    let mut fields = Vec::new();
    for line in splitlines(&read_text(variables_csv)?) {
        let line = strip(line);
        if line.is_empty() || line.starts_with("//") {
            continue;
        }
        let parts: Vec<&str> = line.split(';').collect();
        if parts.len() < 7 {
            continue;
        }
        let (kind, path, iec_type, retain_flag) = (parts[1], parts[2], parts[4], parts[6]);
        if kind == "VAR" && retain_flag == "1" {
            // A CONFIGURATION-level global (`CONFIG0.TOTAL`, a VAR_GLOBAL
            // RETAIN from globals.gvl) is named whole: a program's own
            // retained `TOTAL` would otherwise be a second struct member of
            // the same name. An IEC name never holds `__`, so this cannot
            // collide with a program's.
            let is_global = path.matches('.').count() == 1;
            let c_name = if is_global {
                path.replace('.', "__")
            } else {
                path.rsplit('.').next().unwrap_or(path).to_owned()
            };
            let mut f = Field::new();
            f.insert("path".into(), Value::from(path));
            f.insert("c_name".into(), Value::from(c_name));
            f.insert("type".into(), Value::from(iec_type));
            fields.push(f);
        }
    }
    Ok(fields)
}

/// matiec's C global for a CONFIGURATION-level variable (`CONFIG0.TOTAL`
/// -> `CONFIG0__TOTAL`); None for a program's own.
fn global_name(field_path: &str) -> Option<String> {
    (field_path.matches('.').count() == 1).then(|| field_path.replace('.', "__"))
}

/// The PROGRAM instance a retain field lives in: its own variable
/// (`CONFIG0.RES0.P0.N`), or a member of a function block instance nested
/// in it at any depth (`CONFIG0.RES0.P0.T.EN`, `...P0.C.INNER.X`).
pub fn owning_program(field_path: &str, program_paths: &[&str]) -> Result<String, SpecError> {
    let mut best: Option<&str> = None;
    for p in program_paths {
        if field_path.starts_with(&format!("{p}.")) && best.is_none_or(|b| p.len() > b.len()) {
            best = Some(p);
        }
    }
    best.map(str::to_owned).ok_or_else(|| {
        SpecError::new(format!(
            "retain field {} doesn't belong to any known PROGRAM instance",
            wasmplc_modkit::python_text::str_repr(field_path)
        ))
    })
}

fn text<'f>(f: &'f Field, key: &str) -> &'f str {
    f.get(key).and_then(Value::as_str).unwrap_or_default()
}

/// `f.get(key)` where the Python tested it for truth: a non-empty string.
fn truthy_text<'f>(f: &'f Field, key: &str) -> Option<&'f str> {
    f.get(key).and_then(Value::as_str).filter(|s| !s.is_empty())
}

/// Reads gen_dir/VARIABLES.csv, writes gen_dir/{retain_layout.h,
/// retain_bridge.c}. Returns (symbols, retain_size) - symbols already
/// shaped for wasmplc.symbols, offsets relative to the retain region.
///
/// extra_fields ({path, c_name, type}) are appended to retain_t AFTER the
/// ST fields and emitted as retain symbols, but excluded from the
/// backup/restore copies: they belong to a runtime that reads and writes
/// the region directly (the Python RETAIN keys, toolchain/py_tasks - there
/// is no matiec instance global to copy them from or to). Same layout
/// pass, so path+type migration treats them exactly like every other
/// retained variable.
pub fn generate_retain_bridge(
    gen_dir: &Path,
    extra_fields: &[Field],
    aggregate_fields: &[ElementField],
) -> Result<(Vec<Field>, u64), GenerateError> {
    let variables_csv = gen_dir.join("VARIABLES.csv");
    if !variables_csv.exists() {
        return Err(SpecError::new(format!(
            "expected {} - did iec2c run?",
            variables_csv.display()
        ))
        .into());
    }

    let programs = parse_programs_section(&variables_csv)?;
    if programs.is_empty() {
        return Err(SpecError::new(format!(
            "no PROGRAM instance found in {}",
            variables_csv.display()
        ))
        .into());
    }
    let program_paths: Vec<&str> = programs.keys().map(String::as_str).collect();
    let mut all_fields = extract_retain_fields(&variables_csv)?;
    // A FIELD NAME FROM THE WHOLE PATH under its program instance, not its
    // last segment: two retained TONs both have an `EN`, and two program
    // instances may both retain an `N` - one name each would be two struct
    // members of the same name. `P0__T__EN`, `P0__N`; a global keeps its
    // own (`CONFIG0__TOTAL`).
    for f in &mut all_fields {
        let path = text(f, "path").to_owned();
        if global_name(&path).is_none() {
            let owner = owning_program(&path, &program_paths)?;
            let rest = &path[owner.len() + 1..];
            let instance = owner.rsplit('.').next().unwrap_or_default();
            f.insert(
                "c_name".into(),
                Value::from(format!("{instance}__{}", rest.replace('.', "__"))),
            );
        }
    }
    for f in &all_fields {
        // Refused, not skipped: the aux region can leave an enumeration out
        // and lose nothing but a live value, but leaving a RETAIN out would
        // silently drop the one thing its declaration asks for - its value
        // surviving an online change. The region has no layout for a type
        // wasmplc-core/spec/abi.md §6 has no row for.
        let iec = text(f, "type");
        if iec_type(iec).is_none() {
            return Err(SpecError::new(format!(
                "{}: a RETAIN {iec} cannot be kept yet - retained values \
                 need a fixed layout, and {iec} has none so far (wasmplc-core/spec/abi.md §6). \
                 Remove RETAIN from it, or keep the value in a type that has one",
                text(f, "path")
            ))
            .into());
        }
    }
    // The elements of RETAIN arrays and structures (retained_aggregate_fields),
    // each carrying its own C access path.
    all_fields.extend(aggregate_fields.iter().map(ElementField::as_field));
    if all_fields.len() > MAX_RETAINED_VALUES {
        return Err(SpecError::new(format!(
            "{} retained values - past the {MAX_RETAINED_VALUES} a runtime \
             carries across an online change (an array counts each element). Keep fewer \
             values RETAIN",
            all_fields.len()
        ))
        .into());
    }
    for f in extra_fields {
        let mut unbridged = f.clone();
        unbridged.insert("bridged".into(), Value::Bool(false));
        all_fields.push(unbridged);
    }

    let (laid_out, retain_size) = build_retain_layout(&all_fields)?;
    // Drop the synthetic magic.
    let user_fields: Vec<&Field> = laid_out
        .iter()
        .filter(|f| !f.get("path").is_none_or(Value::is_null))
        .collect();

    let mut header_lines = vec![
        "/* retain_layout.h - GENERATED by toolchain/matiec_retain.py. Do not edit by hand. */"
            .to_owned(),
        "#ifndef WASMPLC_RETAIN_LAYOUT_H".to_owned(),
        "#define WASMPLC_RETAIN_LAYOUT_H".to_owned(),
        "#include <stdint.h>".to_owned(),
        String::new(),
        "typedef struct {".to_owned(),
        "    uint32_t magic;".to_owned(),
    ];
    for f in &user_fields {
        header_lines.push(format!("    {}", c_field(f)));
    }
    header_lines.extend([
        format!("}} retain_t; /* {retain_size} bytes */"),
        String::new(),
        "#endif".to_owned(),
    ]);
    std::fs::write(
        gen_dir.join("retain_layout.h"),
        header_lines.join("\n") + "\n",
    )?;

    // Only PROGRAM instances are C globals; a function block instance is a
    // member of one, reached through it.
    let mut externs: Vec<String> = programs
        .iter()
        .map(|(path, pou_type)| {
            let (resource, instance) = last_two_segments(path);
            format!("extern {pou_type}_data__ {resource}__{instance};")
        })
        .collect();

    // The C lvalue that holds the field's value: an element's own path, a
    // global's own wrapper, or the field inside its PROGRAM instance -
    // through every function block instance on the way
    // (`RES0__P0.T.EN.value`).
    let access_for = |f: &Field| -> Result<String, SpecError> {
        if let Some(access) = truthy_text(f, "access") {
            return Ok(access.to_owned());
        }
        let field_path = text(f, "path");
        if let Some(global) = global_name(field_path) {
            return Ok(format!("{global}.value"));
        }
        let owner = owning_program(field_path, &program_paths)?;
        let (resource, instance) = last_two_segments(&owner);
        Ok(format!(
            "{resource}__{instance}.{}.value",
            &field_path[owner.len() + 1..]
        ))
    };

    let bridged_fields: Vec<&Field> = user_fields
        .iter()
        .copied()
        .filter(|f| f.get("bridged").is_none_or(value_is_truthy))
        .collect();
    for f in &bridged_fields {
        if truthy_text(f, "access").is_some() {
            // An element: a global aggregate's extern names matiec's own C
            // type for it (Config*.h), once.
            if let Some(extern_declaration) = truthy_text(f, "extern") {
                if !externs.iter().any(|e| e == extern_declaration) {
                    externs.push(extern_declaration.to_owned());
                }
            }
            continue;
        }
        if let Some(global) = global_name(text(f, "path")) {
            externs.push(format!("extern __IEC_{}_t {global};", text(f, "type")));
        }
    }
    let mut bridge_lines = vec![
        "/* retain_bridge.c - GENERATED by toolchain/matiec_retain.py. Do not edit by hand. */"
            .to_owned(),
        "#include \"retain_layout.h\"".to_owned(),
        "#include \"POUS.h\"".to_owned(),
        VALUES_INCLUDE.to_owned(),
    ];
    bridge_lines.extend(offset_asserts("retain_t", &laid_out));
    bridge_lines.push(String::new());
    bridge_lines.extend(externs);
    bridge_lines.extend([
        String::new(),
        "void wasmplc_retain_restore(retain_t *RET) {".to_owned(),
    ]);
    for f in &bridged_fields {
        bridge_lines.push(format!(
            "    {}",
            copy_in(
                text(f, "type"),
                &access_for(f)?,
                &format!("RET->{}", text(f, "c_name"))
            )
        ));
    }
    bridge_lines.extend([
        "}".to_owned(),
        String::new(),
        "void wasmplc_retain_backup(retain_t *RET) {".to_owned(),
    ]);
    for f in &bridged_fields {
        bridge_lines.push(format!(
            "    {}",
            copy_out(
                text(f, "type"),
                &format!("RET->{}", text(f, "c_name")),
                &access_for(f)?
            )
        ));
    }
    bridge_lines.extend(["}".to_owned(), String::new()]);
    // A Python RETAIN key has no instance global (see extra_fields), so it
    // has no case: refused, like an offset that holds nothing.
    let types: IndexMap<&str, &str> = bridged_fields
        .iter()
        .map(|f| (text(f, "c_name"), text(f, "type")))
        .collect();
    let mut write_fields = Vec::with_capacity(bridged_fields.len());
    for f in &bridged_fields {
        write_fields.push((
            f.get("offset").and_then(Value::as_u64).unwrap_or_default(),
            text(f, "c_name").to_owned(),
            access_for(f)?,
        ));
    }
    let store = |c_name: &str, access: &str, field: &str| {
        copy_in(
            types.get(c_name).copied().unwrap_or_default(),
            access,
            field,
        )
    };
    bridge_lines.extend(write_function(
        "wasmplc_retain_write",
        "retain_t",
        "RET",
        &write_fields,
        Some(&store),
    ));
    std::fs::write(gen_dir.join("retain_bridge.c"), bridge_lines.join("\n"))?;

    let symbols = user_fields
        .iter()
        .map(|f| {
            let mut symbol = Field::new();
            for key in ["path", "type", "offset", "size"] {
                symbol.insert(key.into(), f.get(key).cloned().unwrap_or(Value::Null));
            }
            symbol.insert("flags".into(), Value::from(vec!["retain"]));
            if let Some(of) = f.get("of").filter(|of| value_is_truthy(of)) {
                symbol.insert("of".into(), of.clone());
            }
            symbol
        })
        .collect();
    Ok((symbols, retain_size))
}

/// Python's truth of a JSON-shaped value.
pub(crate) fn value_is_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|x| x != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}
