//! matiec_symbols - extract a wasmplc.symbols table from matiec's own
//! output (LOCATED_VARIABLES.h + VARIABLES.csv), instead of a hand-written
//! JSON spec (gen_layout's job for the no-matiec path). Ported from
//! ../matiec_symbols.py.
//!
//! matiec declares each located variable as its own independent global
//! (named by hardware address, e.g. `__IX0_0`, via LOCATED_VARIABLES.h's
//! X-macro list). Since wasmplc-1 (wasmplc-core/spec/abi.md §2a) the
//! ABI-visible process image is a vendor-style bit-packed byte array, laid
//! out from each variable's ADDRESS - I space ‖ Q space ‖ M space, `%IX0.3`
//! = I byte 0 bit 3, `%IW2` = I bytes 2-3 little-endian - not from
//! declaration order. matiec_glue.c keeps matiec's per-variable struct as a
//! private shadow and copies in/out of the packed image around each scan;
//! the copy loops read the SAME address tokens out of LOCATED_VARIABLES.h
//! that [`packed_layout`] parses here, and the space sizes the glue can't
//! compute in the preprocessor arrive via the generated pi_layout.h the
//! build writes from THIS module's numbers - one layout algorithm, one
//! source of truth (retain_layout.h/aux_layout.h precedent).
//!
//! Friendly variable names (what the ST programmer typed, e.g. "DI0")
//! don't appear in LOCATED_VARIABLES.h at all - only the
//! hardware-address-derived name does. matiec's generated init code pairs
//! the two ([`extract_symbols`]).
//!
//! Public API:
//! - `pub const MAX_SPACE_BYTES: i128`
//! - `pub struct LocatedVariable { c_name, iec_type, flags, io_class,
//!   size_class, address: Vec<i128> }` - a `__LOCATED_VAR` line, the
//!   Python's dict of `_parse_located_variables`.
//! - `pub fn parse_located_variables(path: &Path) -> io::Result<Vec<LocatedVariable>>`
//! - `pub struct PackedField { c_name, iec_type, flags, offset: u64,
//!   size: u64, bit: Option<u8> }`
//! - `pub struct PackedSpaces { i_bytes, q_base, m_base, size: u64 }`
//! - `pub fn packed_layout(fields: &[LocatedVariable]) -> Result<(Vec<PackedField>, PackedSpaces), SpecError>`
//!   — prints the overlap warnings on stderr, as the Python did;
//!   `packed_layout_with_warnings` returns them instead, as a third item.
//! - `pub fn check_unique_locations(gen_dir: &Path) -> Result<(), GenerateError>`
//! - `pub fn extract_symbols(gen_dir: &Path) -> Result<(Vec<Field>, u64, PackedSpaces), GenerateError>`
//!   — symbols are `{path, type, offset, size, flags[, bit]}` maps.
//! - `pub fn iec_paths(symbols: &[Field]) -> Vec<Field>`
//!
//! Errors: the Python raised gen_layout's SpecError; a file that could not
//! be read was its OSError. Both are [`GenerateError`] here (`Spec`, `Io`);
//! `Display` of `Spec` is the message alone.

use std::path::Path;
use std::sync::LazyLock;

use indexmap::IndexMap;
use regex::Regex;
use serde_json::Value;
use wasmplc_modkit::gen_layout::{iec_type, Field, GenerateError, SpecError};
use wasmplc_modkit::python_text::str_repr;

use crate::matiec_values::{python_int, python_regex, read_text, splitlines, strip};

static LOCATED_VAR: LazyLock<Regex> = LazyLock::new(|| {
    python_regex(r"^__LOCATED_VAR\(\s*(\w+)\s*,\s*(\w+)\s*,\s*(\w)\s*,\s*(\w)\s*,\s*([\d\s,]+)\)")
});

/// Size class letter -> located width in bytes (matiec's X/B/W/D/L).
fn size_class_bytes(size_class: &str) -> Option<u64> {
    match size_class {
        "B" => Some(1),
        "W" => Some(2),
        "D" => Some(4),
        "L" => Some(8),
        _ => None,
    }
}

/// Mirrors scan_engine.c's MAX_PI_BYTES: a sparse address like %IW30000
/// should fail HERE with a named address, not at load with a bare
/// INVALID_MODULE.
pub const MAX_SPACE_BYTES: i128 = 32768;

const ACCEPTED_FORM: &str = "wasmplc-1 accepts %[IQM]X<byte>.<bit> (bit 0-7) for BOOLs and \
     %[IQM]B/W/D/L<byte> for byte/word/dword/lword views - hierarchical \
     (%IX1.2.3) and single-index bit (%IX5) addresses are not part of it";

/// `__IX0_0` -> `%IX0.0`.
fn pretty(mangled: &str) -> String {
    format!("%{}", mangled.trim_start_matches('_').replace('_', "."))
}

/// One `__LOCATED_VAR(type, name, class, size, address...)` line of
/// LOCATED_VARIABLES.h.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocatedVariable {
    pub c_name: String,
    pub iec_type: String,
    pub flags: Vec<String>,
    pub io_class: String,
    pub size_class: String,
    pub address: Vec<i128>,
}

/// Every located variable of a LOCATED_VARIABLES.h, in its order.
pub fn parse_located_variables(path: &Path) -> std::io::Result<Vec<LocatedVariable>> {
    let mut fields = Vec::new();
    for line in splitlines(&read_text(path)?) {
        let Some(m) = LOCATED_VAR.captures(strip(line)) else {
            continue;
        };
        let io_class = m[3].to_owned();
        let flags = match io_class.as_str() {
            "I" => vec!["input".to_owned()],
            "Q" => vec!["output".to_owned()],
            _ => Vec::new(),
        };
        let address = m[5]
            .replace(' ', "")
            .split(',')
            .filter(|d| !d.is_empty())
            .map(|d| python_int(d).expect("matiec writes addresses as decimal numbers"))
            .collect();
        fields.push(LocatedVariable {
            c_name: m[2].to_owned(),
            iec_type: m[1].to_owned(),
            flags,
            io_class,
            size_class: m[4].to_owned(),
            address,
        });
    }
    Ok(fields)
}

/// A located variable's place in the packed image.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackedField {
    pub c_name: String,
    pub iec_type: String,
    pub flags: Vec<String>,
    /// Absolute, in the concatenated image.
    pub offset: u64,
    pub size: u64,
    pub bit: Option<u8>,
}

/// The packed image's shape, for pi_layout.h.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PackedSpaces {
    pub i_bytes: u64,
    pub q_base: u64,
    pub m_base: u64,
    pub size: u64,
}

/// Address-derived packed-image layout (wasmplc-core/spec/abi.md §2a).
///
/// Returns (laid_out_fields, spaces) where each field has its offset
/// (absolute in the concatenated image), size and bit, and spaces is
/// {i_bytes, q_base, m_base, size} for pi_layout.h. Overlap among I
/// addresses is the aliasing feature; overlap among Q/M WRITE targets is
/// ambiguous (declaration order, last one wins per scan) and warned about
/// on stderr, not rejected - the legit pattern is one wide view declared
/// for reading next to individual bit writes.
pub fn packed_layout(
    fields: &[LocatedVariable],
) -> Result<(Vec<PackedField>, PackedSpaces), SpecError> {
    let (laid_out, spaces, warnings) = packed_layout_with_warnings(fields)?;
    for warning in warnings {
        eprintln!("{warning}");
    }
    Ok((laid_out, spaces))
}

/// [`packed_layout`], the overlap warnings returned rather than printed.
pub fn packed_layout_with_warnings(
    fields: &[LocatedVariable],
) -> Result<(Vec<PackedField>, PackedSpaces, Vec<String>), SpecError> {
    let mut space_end: [i128; 3] = [0, 0, 0];
    let class_index = |cls: &str| match cls {
        "I" => 0,
        "Q" => 1,
        _ => 2,
    };
    // (field, byte in its space, width, bit)
    let mut parsed: Vec<(&LocatedVariable, i128, u64, Option<u8>)> = Vec::new();
    for f in fields {
        let (cls, sz, addr) = (f.io_class.as_str(), f.size_class.as_str(), &f.address);
        let pretty = pretty(&f.c_name);
        if !matches!(cls, "I" | "Q" | "M") {
            return Err(SpecError::new(format!(
                "{pretty}: unsupported I/O class {} - {ACCEPTED_FORM}",
                str_repr(cls)
            )));
        }
        let (byte, width, bit_index) = if sz == "X" {
            if addr.len() != 2 {
                return Err(SpecError::new(format!(
                    "{pretty}: bit addresses need exactly byte.bit - {ACCEPTED_FORM}"
                )));
            }
            let (byte, bit) = (addr[0], addr[1]);
            if !(0..=7).contains(&bit) {
                return Err(SpecError::new(format!("{pretty}: bit index must be 0..7")));
            }
            if f.iec_type != "BOOL" {
                return Err(SpecError::new(format!(
                    "{pretty}: a bit address must be BOOL, not {}",
                    f.iec_type
                )));
            }
            (byte, 1, Some(bit as u8))
        } else {
            let Some(width) = size_class_bytes(sz) else {
                return Err(SpecError::new(format!(
                    "{pretty}: unsupported size class {} - {ACCEPTED_FORM}",
                    str_repr(sz)
                )));
            };
            if addr.len() != 1 {
                return Err(SpecError::new(format!(
                    "{pretty}: {sz}-class addresses take a single byte index - {ACCEPTED_FORM}"
                )));
            }
            let Some(declared) = iec_type(&f.iec_type) else {
                return Err(SpecError::new(format!(
                    "{pretty}: unknown IEC type {}",
                    str_repr(&f.iec_type)
                )));
            };
            if declared.size != width {
                return Err(SpecError::new(format!(
                    "{pretty}: %{cls}{sz} is a {width}-byte location but {} \
                     is {} bytes - declare a type matching the size class",
                    f.iec_type, declared.size
                )));
            }
            (addr[0], width, None)
        };
        let end = byte + width as i128;
        if end > MAX_SPACE_BYTES {
            return Err(SpecError::new(format!(
                "{pretty}: address ends at byte {end}, over the {MAX_SPACE_BYTES}-byte \
                 per-space cap (scan_engine's MAX_PI_BYTES)"
            )));
        }
        let slot = &mut space_end[class_index(cls)];
        *slot = (*slot).max(end);
        parsed.push((f, byte, width, bit_index));
    }

    // Every end is within 0..=MAX_SPACE_BYTES here.
    let [i_end, q_end, m_end] = space_end.map(|end| end as u64);
    let spaces = PackedSpaces {
        i_bytes: i_end,
        q_base: i_end,
        m_base: i_end + q_end,
        size: i_end + q_end + m_end,
    };
    let base_of = [0, spaces.q_base, spaces.m_base];

    let mut laid_out = Vec::with_capacity(parsed.len());
    // (absolute bit start, absolute bit end, pretty) of the Q/M fields.
    let mut write_spans: Vec<(u64, u64, String)> = Vec::new();
    for (f, byte, width, bit) in parsed {
        let offset = base_of[class_index(&f.io_class)] + byte as u64;
        laid_out.push(PackedField {
            c_name: f.c_name.clone(),
            iec_type: f.iec_type.clone(),
            flags: f.flags.clone(),
            offset,
            size: width,
            bit,
        });
        if matches!(f.io_class.as_str(), "Q" | "M") {
            let start = offset * 8 + bit.map_or(0, u64::from);
            let length = if bit.is_some() { 1 } else { width * 8 };
            write_spans.push((start, start + length, pretty(&f.c_name)));
        }
    }

    write_spans.sort();
    let warnings = write_spans
        .windows(2)
        .filter(|pair| pair[1].0 < pair[0].1)
        .map(|pair| {
            format!(
                "wasmplc-build: warning: {} and {} overlap - if both are written in \
                 the same scan, the later declaration wins (wasmplc-core/spec/abi.md §2a)",
                pair[0].2, pair[1].2
            )
        })
        .collect();
    Ok((laid_out, spaces, warnings))
}

/// Fail loudly when two declarations share one hardware address.
///
/// matiec itself accepts e.g. a program-text `AT %IX0.0` alongside an
/// io_map-spliced global at the same address (exit code 0!) and emits
/// LOCATED_VARIABLES.h with the duplicate __LOCATED_VAR line - which then
/// dies in the C stage as a duplicate struct member, buried under
/// misleading compiler errors. Catch it here, right after iec2c, and name
/// the address instead.
pub fn check_unique_locations(gen_dir: &Path) -> Result<(), GenerateError> {
    let fields = parse_located_variables(&gen_dir.join("LOCATED_VARIABLES.h"))?;
    let mut seen = std::collections::HashSet::new();
    let mut duplicates: Vec<&str> = Vec::new();
    for field in &fields {
        let name = field.c_name.as_str();
        if seen.contains(name) && !duplicates.contains(&name) {
            duplicates.push(name);
        }
        seen.insert(name);
    }
    if !duplicates.is_empty() {
        // __IX0_0 -> %IX0.0
        let named: Vec<String> = duplicates.iter().map(|d| pretty(d)).collect();
        return Err(SpecError::new(format!(
            "hardware address declared more than once: {} - every located \
             address must be unique across the whole project. If this project has \
             an io_map.json, its channels own their addresses: remove the \
             conflicting `AT %...` declaration from the program text and reference \
             the channel through VAR_EXTERNAL instead",
            named.join(", ")
        ))
        .into());
    }
    Ok(())
}

// Reliable mangled-address-name <-> friendly-path pairing, from matiec's
// own generated init code (NOT a positional join of LOCATED_VARIABLES.h
// against VARIABLES.csv - those two order located variables differently
// once a project mixes CONFIGURATION-level globals, e.g. io_map channels,
// with PROGRAM-local located vars like a `word AT %IW0` view, and the
// positional zip then scrambles every symbol).

/// (scope, field, mangled)
static INIT_GLOBAL_LOCATED: LazyLock<Regex> =
    LazyLock::new(|| python_regex(r"__INIT_GLOBAL_LOCATED\(\s*(\w+)\s*,\s*(\w+)\s*,\s*(\w+)\s*,"));
/// (mangled, field-of-instance)
static INIT_LOCATED: LazyLock<Regex> =
    LazyLock::new(|| python_regex(r"__INIT_LOCATED\(\s*\w+\s*,\s*(\w+)\s*,\s*[^,]*->(\w+)\s*,"));
static POU_INIT_FN: LazyLock<Regex> = LazyLock::new(|| python_regex(r"\bvoid\s+(\w+)_init__\s*\("));

/// VARIABLES.csv's `// Programs` section: POU type -> instance paths
/// (e.g. MAIN -> ["CONFIG0.RES0.INSTANCE0"]).
fn programs_by_pou(gen_dir: &Path) -> std::io::Result<IndexMap<String, Vec<String>>> {
    let mut out: IndexMap<String, Vec<String>> = IndexMap::new();
    let mut in_programs = false;
    for line in splitlines(&read_text(&gen_dir.join("VARIABLES.csv"))?) {
        let s = strip(line);
        if s.starts_with("// Programs") {
            in_programs = true;
            continue;
        }
        if s.starts_with("//") {
            in_programs = false;
            continue;
        }
        if !in_programs || s.is_empty() {
            continue;
        }
        let parts: Vec<&str> = s.split(';').collect();
        if parts.len() >= 3 && !parts[1].is_empty() && !parts[2].is_empty() {
            out.entry(parts[2].to_owned())
                .or_default()
                .push(parts[1].to_owned());
        }
    }
    Ok(out)
}

/// The generated `*.c` files of `gen_dir`, sorted by name (the Python's
/// `sorted(gen_dir.glob("*.c"))`).
pub(crate) fn sorted_c_files(gen_dir: &Path) -> std::io::Result<Vec<std::path::PathBuf>> {
    let mut files = files_with_extension(gen_dir, "c")?;
    files.sort();
    Ok(files)
}

/// `gen_dir.glob("*.<extension>")`, in the directory's own order as the
/// Python's glob gave it.
pub(crate) fn files_with_extension(
    dir: &Path,
    extension: &str,
) -> std::io::Result<Vec<std::path::PathBuf>> {
    let suffix = format!(".{extension}");
    let mut files = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        if name.to_str().is_some_and(|n| n.ends_with(&suffix)) {
            files.push(entry.path());
        }
    }
    Ok(files)
}

/// {mangled address name -> full dotted path} from matiec's generated init
/// code, where the two are explicitly paired:
///   - `__INIT_GLOBAL_LOCATED(SCOPE, FIELD, __MANGLED, ...)` -> SCOPE.FIELD
///   - `__INIT_LOCATED(TYPE, __MANGLED, data__->FIELD, ...)` inside a
///     `<POU>_init__` -> instance.FIELD for each instance of that POU.
fn located_path_by_mangled(gen_dir: &Path) -> std::io::Result<IndexMap<String, String>> {
    let programs = programs_by_pou(gen_dir)?;
    let mut mapping = IndexMap::new();
    for c_file in sorted_c_files(gen_dir)? {
        let text = read_text(&c_file)?;
        for m in INIT_GLOBAL_LOCATED.captures_iter(&text) {
            mapping.insert(m[3].to_owned(), format!("{}.{}", &m[1], &m[2]));
        }
        let mut current_pou: Option<String> = None;
        for line in splitlines(&text) {
            if let Some(function) = POU_INIT_FN.captures(line) {
                current_pou = Some(function[1].to_owned());
            }
            if let (Some(m), Some(pou)) = (INIT_LOCATED.captures(line), &current_pou) {
                for instance in programs.get(pou).into_iter().flatten() {
                    mapping.insert(m[1].to_owned(), format!("{instance}.{}", &m[2]));
                }
            }
        }
    }
    Ok(mapping)
}

/// gen_dir is wherever `iec2c` wrote its output (LOCATED_VARIABLES.h,
/// VARIABLES.csv, POUS.c, ...). Returns (symbols, pi_size, spaces) -
/// spaces feeds the build's generated pi_layout.h so the C glue and this
/// symbol table can never disagree about the packed image's shape.
pub fn extract_symbols(gen_dir: &Path) -> Result<(Vec<Field>, u64, PackedSpaces), GenerateError> {
    let located_h = gen_dir.join("LOCATED_VARIABLES.h");
    let variables_csv = gen_dir.join("VARIABLES.csv");
    if !located_h.exists() || !variables_csv.exists() {
        return Err(SpecError::new(format!(
            "expected LOCATED_VARIABLES.h and VARIABLES.csv in {} - did iec2c run?",
            gen_dir.display()
        ))
        .into());
    }

    let (laid_out, spaces) = packed_layout(&parse_located_variables(&located_h)?)?;
    let path_by_mangled = located_path_by_mangled(gen_dir)?;
    let mut symbols = Vec::with_capacity(laid_out.len());
    for field in laid_out {
        let Some(path) = path_by_mangled.get(&field.c_name) else {
            return Err(SpecError::new(format!(
                "couldn't resolve a friendly path for located variable {} - \
                 matiec's generated init code is missing its __INIT_*LOCATED pairing",
                field.c_name
            ))
            .into());
        };
        let mut entry = Field::new();
        entry.insert("path".into(), Value::from(path.as_str()));
        entry.insert("type".into(), Value::from(field.iec_type));
        entry.insert("offset".into(), Value::from(field.offset));
        entry.insert("size".into(), Value::from(field.size));
        entry.insert("flags".into(), Value::from(field.flags));
        if let Some(bit) = field.bit {
            entry.insert("bit".into(), Value::from(bit));
        }
        symbols.push(entry);
    }
    Ok((symbols, spaces.size, spaces))
}

/// The symbols with their paths as IEC 61131-3 writes one (Ed.3 6.8.2, of
/// VAR_CONFIG and VAR_ACCESS; wasmplc-core/spec/abi.md §4): "the complete
/// hierarchical concatenation of instance names, beginning with the name
/// of the resource (if any), followed by the name of the program instance
/// (if any), followed by the name(s) of the function block instance(s) (if
/// any)", the variable's name last - `RES0.INSTANCE0.X`, and a global of
/// the configuration by its name alone, `X`.
///
/// matiec begins every path with the configuration's name
/// (`CONFIG0.RES0.INSTANCE0.X`, MATIEC.md §6), and everything in this
/// toolchain that reads its output works on those; this is where they
/// leave it. One configuration is one module, so the name it drops tells
/// nothing apart. An element's `of.path` - its array or structure -
/// changes with it.
pub fn iec_paths(symbols: &[Field]) -> Vec<Field> {
    let path_of = |s: &Field| {
        s.get("path")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned()
    };
    let mut firsts: Vec<String> = Vec::new();
    for s in symbols {
        let path = path_of(s);
        if let Some((first, _)) = path.split_once('.') {
            if !firsts.iter().any(|f| f == first) {
                firsts.push(first.to_owned());
            }
        }
    }
    if firsts.len() != 1 {
        // No symbol, or paths that are not one configuration's: nothing
        // here knows what to drop.
        return symbols.to_vec();
    }
    let prefix = format!("{}.", firsts[0]);
    let iec = |path: &str| path.strip_prefix(&prefix).unwrap_or(path).to_owned();

    symbols
        .iter()
        .map(|s| {
            let mut out = s.clone();
            out.insert("path".into(), Value::from(iec(&path_of(s))));
            if let Some(Value::Object(of)) = s.get("of") {
                let mut of = of.clone();
                let of_path = of
                    .get("path")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                of.insert("path".into(), Value::from(iec(&of_path)));
                out.insert("of".into(), Value::Object(of));
            }
            out
        })
        .collect()
}
