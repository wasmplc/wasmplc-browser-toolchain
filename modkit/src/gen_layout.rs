//! The located-variable accessor generator (gen_layout.py, ported).
//!
//! ARCHITECTURE.md §4.1 calls this "located-variable accessor macros [that]
//! bind the generated code to the process-image layout." This is the
//! no-matiec path: a single JSON spec of variables is the one source of
//! truth, generating both the C struct/header (which hand-written scan
//! logic links against, shaped like what matiec would emit) and the
//! wasmplc.symbols/wasmplc.identity payloads. Byte offsets are computed
//! once, here, instead of hand-duplicated between a C header and a symbol
//! table. Real matiec output goes through a different path instead - the
//! toolchain's `st` mode with its matiec glue and symbol table - since
//! matiec's own variable model (independent globals, not a struct) doesn't
//! come from a spec file at all; [`layout_fields`] is shared between both
//! paths.
//!
//! [`generate`] writes OUT_DIR/{process_image.h, process_image.c,
//! identity.json, symbols.json}, byte for byte what gen_layout.py wrote.
//!
//! # Fields
//!
//! A field is a JSON object ([`Field`]), as the Python's dicts were: the
//! keys this module reads are `path` (a string, or `null` for the retain
//! region's magic word), `c_name`, `type` (an IEC type name) and `flags`
//! (a list). Callers put keys of their own in too (`c_access`, `extern`,
//! `of`, ...); [`layout_fields`] keeps every one, in order, and adds
//! `c_type`, `size` and `offset` - a key already there keeps its place and
//! takes the new value, as `{**f, "c_type": ...}` did.
//!
//! # Public API
//!
//! - `pub type Field = serde_json::Map<String, Value>`
//! - `pub struct IecType { pub c_type: &'static str, pub size: u64 }`
//! - `pub const IEC_TYPES: &[(&str, IecType)]` - the table, in the
//!   Python's order; `pub fn iec_type(name: &str) -> Option<IecType>` is
//!   `IEC_TYPES.get(name)` (and `name in IEC_TYPES` is `.is_some()`).
//! - `pub const TIME_TYPES: &[&str]`, `pub fn is_time_type(name: &str) -> bool`
//! - `pub const BYTES: &[&str]`, `pub fn is_bytes_type(name: &str) -> bool`
//! - `pub fn is_c_identifier(name: &str) -> bool` - the Python's
//!   `C_IDENTIFIER.match`
//! - `pub struct SpecError` - `SpecError::new(message)`, `.message()`;
//!   `Display` writes the message alone, as `str(exc)` did
//! - `pub fn c_field(f: &Field) -> String`
//! - `pub fn layout_fields(fields: &[Field]) -> Result<(Vec<Field>, u64), SpecError>`
//! - `pub fn offset_asserts(struct_name: &str, laid_out: &[Field]) -> Vec<String>`
//! - `pub type StoreFn<'a> = &'a dyn Fn(&str, &str, &str) -> String`
//! - `pub fn write_function(name: &str, struct_name: &str, region: &str,
//!   fields: &[(u64, String, String)], store: Option<StoreFn>) -> Vec<String>`
//! - `pub fn build_retain_layout(user_fields: &[Field]) -> Result<(Vec<Field>, u64), SpecError>`
//! - `pub fn emit_header(pi_fields: &[Field], pi_size: u64, retain_fields: &[Field], retain_size: u64) -> String`
//! - `pub fn emit_c() -> &'static str`
//! - `pub fn emit_symbols(pi_fields: &[Field], retain_fields: &[Field]) -> Result<Vec<Value>, SpecError>`
//! - `pub struct GenerateStats { pub pi_size: u64, pub retain_size: u64, pub symbol_count: usize }`
//! - `pub enum GenerateError { Spec(SpecError), Io(std::io::Error) }`
//! - `pub fn generate(spec: &Value, out_dir: &Path) -> Result<GenerateStats, GenerateError>`
//!
//! The Python's command line (`gen_layout.py SPEC.json -o OUT_DIR`) is not
//! ported: nothing runs it; the toolchain's `spec` mode calls [`generate`].

use std::fmt;
use std::path::Path;

use serde_json::{Map, Value};

use crate::python_text::{dumps_with, python_repr, str_repr, Dumps};

/// A variable as the Python's dicts held it: see the module doc.
pub type Field = Map<String, Value>;

/// An IEC type's C type and size in bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IecType {
    pub c_type: &'static str,
    pub size: u64,
}

const fn iec(c_type: &'static str, size: u64) -> IecType {
    IecType { c_type, size }
}

/// IEC type -> (C type, size in bytes). wasmplc-core/spec/abi.md §6.
/// Natural alignment (align == size) holds for the scalars on wasm32 and
/// every host architecture this project targets - no compiler-specific
/// padding surprises to worry about. A STRING is bytes, and aligns to
/// one: see [`BYTES`].
pub const IEC_TYPES: &[(&str, IecType)] = &[
    ("BOOL", iec("uint8_t", 1)),
    ("SINT", iec("int8_t", 1)),
    ("INT", iec("int16_t", 2)),
    ("DINT", iec("int32_t", 4)),
    ("LINT", iec("int64_t", 8)),
    ("USINT", iec("uint8_t", 1)),
    ("UINT", iec("uint16_t", 2)),
    ("UDINT", iec("uint32_t", 4)),
    ("ULINT", iec("uint64_t", 8)),
    ("REAL", iec("float", 4)),
    ("LREAL", iec("double", 8)),
    ("BYTE", iec("uint8_t", 1)),
    ("WORD", iec("uint16_t", 2)),
    ("DWORD", iec("uint32_t", 4)),
    ("LWORD", iec("uint64_t", 8)),
    // IEC's own representation (Ed.3 Table 10, of LTIME, LDATE, LTOD and
    // LDT): a signed 64-bit integer of nanoseconds. TIME is a duration,
    // DATE and DT count from 1970-01-01-00:00:00, TOD from midnight.
    ("TIME", iec("int64_t", 8)),
    ("DATE", iec("int64_t", 8)),
    ("TOD", iec("int64_t", 8)),
    ("DT", iec("int64_t", 8)),
    // STRING[126]: its characters, then a zero byte - n + 1 bytes for a
    // STRING[n]. 126 is the longest a program compiled here holds.
    ("STRING", iec("char", 127)),
];

/// `IEC_TYPES.get(name)`.
pub fn iec_type(name: &str) -> Option<IecType> {
    IEC_TYPES
        .iter()
        .find(|(known, _)| *known == name)
        .map(|(_, t)| *t)
}

/// The time types: one representation, four meanings.
pub const TIME_TYPES: &[&str] = &["TIME", "DATE", "TOD", "DT"];

/// `name in TIME_TYPES`.
pub fn is_time_type(name: &str) -> bool {
    TIME_TYPES.contains(&name)
}

/// The types that are bytes rather than a C scalar: they align to one
/// byte and are declared as an array.
pub const BYTES: &[&str] = &["STRING"];

/// `name in BYTES`.
pub fn is_bytes_type(name: &str) -> bool {
    BYTES.contains(&name)
}

/// `C_IDENTIFIER.match(name)`: `^[A-Za-z_][A-Za-z0-9_]*$`. Python's `$`
/// also matches before a final newline, so `"abc\n"` passes, as it did.
pub fn is_c_identifier(name: &str) -> bool {
    let name = name.strip_suffix('\n').unwrap_or(name);
    let mut chars = name.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// A spec the layout cannot be made from; its message is for a person.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpecError(String);

impl SpecError {
    pub fn new(message: impl Into<String>) -> Self {
        SpecError(message.into())
    }

    pub fn message(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for SpecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SpecError {}

/// `str(value)` of the Python value the JSON is.
fn python_str(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        other => python_repr(other),
    }
}

/// `f[key]`: a key that is not there is what Python's KeyError said,
/// `'key'`.
fn key<'a>(f: &'a Field, name: &str) -> Result<&'a Value, SpecError> {
    f.get(name).ok_or_else(|| SpecError::new(str_repr(name)))
}

/// `f[key]` written into C or a message: present by construction (a field
/// [`layout_fields`] laid out), else written as Python's KeyError would
/// have stopped the build - never reached by the toolchain's own callers.
fn text_of(f: &Field, name: &str) -> String {
    f.get(name).map(python_str).unwrap_or_default()
}

/// A laid-out field's declaration in its region's struct.
pub fn c_field(f: &Field) -> String {
    let c_type = text_of(f, "c_type");
    let c_name = text_of(f, "c_name");
    if f.get("type")
        .and_then(Value::as_str)
        .is_some_and(is_bytes_type)
    {
        return format!("{c_type} {c_name}[{}];", text_of(f, "size"));
    }
    format!("{c_type} {c_name};")
}

/// Computes natural-alignment offsets in declaration order - the same
/// rule a C compiler applies to a struct of these same fields in this
/// same order, which is what makes the generated header and the
/// generated symbol table guaranteed consistent: one algorithm, one pass.
pub fn layout_fields(fields: &[Field]) -> Result<(Vec<Field>, u64), SpecError> {
    let mut offset: u64 = 0;
    let mut max_align: u64 = 1;
    let mut laid_out = Vec::with_capacity(fields.len());
    for f in fields {
        let type_value = key(f, "type")?;
        let Some(iec) = type_value.as_str().and_then(iec_type) else {
            // f.get('path', f.get('c_name')): a path of null is "None".
            let named = match f.get("path") {
                Some(path) => python_str(path),
                None => f.get("c_name").map_or("None".to_owned(), python_str),
            };
            return Err(SpecError::new(format!(
                "{named}: unknown IEC type {}",
                python_repr(type_value)
            )));
        };
        let c_name = key(f, "c_name")?;
        if !c_name.as_str().is_some_and(is_c_identifier) {
            return Err(SpecError::new(format!(
                "{} is not a valid C identifier",
                python_repr(c_name)
            )));
        }
        let type_name = type_value.as_str().unwrap_or_default();
        let align = if is_bytes_type(type_name) {
            1
        } else {
            iec.size
        };
        max_align = max_align.max(align);
        offset = offset.div_ceil(align) * align;
        let mut placed = f.clone();
        placed.insert("c_type".to_owned(), Value::from(iec.c_type));
        placed.insert("size".to_owned(), Value::from(iec.size));
        placed.insert("offset".to_owned(), Value::from(offset));
        laid_out.push(placed);
        offset += iec.size;
    }
    let total_size = if laid_out.is_empty() {
        0
    } else {
        offset.div_ceil(max_align) * max_align
    };
    Ok((laid_out, total_size))
}

/// C lines that fail the BUILD if the compiler places a field anywhere
/// but where [`layout_fields`] said - the offset the symbol table carries.
/// One algorithm keeps the two in step only while it matches the C rule;
/// a mismatch would appear as a watch showing the neighbour's bytes.
pub fn offset_asserts(struct_name: &str, laid_out: &[Field]) -> Vec<String> {
    let mut lines = vec!["#include <stddef.h>".to_owned()];
    for f in laid_out {
        let c_name = text_of(f, "c_name");
        let offset = text_of(f, "offset");
        lines.push(format!(
            "_Static_assert(offsetof({struct_name}, {c_name}) == {offset}, \
             \"{c_name}: the symbol table says offset {offset}\");"
        ));
    }
    lines
}

/// `store(c_name, c_access, region_field)` of [`write_function`].
pub type StoreFn<'a> = &'a dyn Fn(&str, &str, &str) -> String;

/// C lines for `name`: ONE VARIABLE WITH NO ADDRESS TAKES A VALUE FROM
/// OUTSIDE (wasmplc-core/spec/abi.md §5c), through `region`, a pointer to
/// the region's struct. `fields` is (offset in the region, field name, the
/// C lvalue of the variable the program reads). Both copies change at
/// once - the region's, so a reader sees the value before the next scan,
/// and the program's own - so the next scan's backup cannot put the old
/// value back. 1 when written; 0 for an offset that holds no writable
/// variable, or a size that is not its. `store(c_name, c_access,
/// region_field)` gives the C statement that puts the region's value into
/// the program's variable, where the two are not one C type (a compiler's
/// own time or string): an assignment without it.
pub fn write_function(
    name: &str,
    struct_name: &str,
    region: &str,
    fields: &[(u64, String, String)],
    store: Option<StoreFn>,
) -> Vec<String> {
    let mut lines = vec![
        format!(
            "int {name}({struct_name} *{region}, uint32_t offset, const void *bytes, uint32_t size) {{"
        ),
        format!("    (void){region}; (void)bytes; (void)size;"),
        "    switch (offset) {".to_owned(),
    ];
    for (offset, c_name, c_access) in fields {
        let region_field = format!("{region}->{c_name}");
        let statement = match store {
            Some(store) => store(c_name, c_access, &region_field),
            None => format!("{c_access} = {region_field};"),
        };
        lines.extend([
            format!("    case {offset}:"),
            format!("        if (size != sizeof({region_field})) return 0;"),
            format!("        __builtin_memcpy(&{region_field}, bytes, size);"),
            format!("        {statement}"),
            "        return 1;".to_owned(),
        ]);
    }
    lines.extend(["    }", "    return 0;", "}", ""].map(str::to_owned));
    lines
}

/// Prepends the ABI-required magic word (wasmplc-core/spec/abi.md §5) as a
/// real field so its alignment effect on whatever follows is computed by
/// the same layout pass, not bolted on after the fact.
pub fn build_retain_layout(user_fields: &[Field]) -> Result<(Vec<Field>, u64), SpecError> {
    let mut magic_field = Field::new();
    magic_field.insert("path".to_owned(), Value::Null);
    magic_field.insert("c_name".to_owned(), Value::from("magic"));
    magic_field.insert("type".to_owned(), Value::from("UDINT"));
    magic_field.insert("flags".to_owned(), Value::Array(Vec::new()));
    let mut all = Vec::with_capacity(user_fields.len() + 1);
    all.push(magic_field);
    all.extend_from_slice(user_fields);
    layout_fields(&all)
}

/// process_image.h: both regions' structs.
pub fn emit_header(
    pi_fields: &[Field],
    pi_size: u64,
    retain_fields: &[Field],
    retain_size: u64,
) -> String {
    let mut lines: Vec<String> = [
        "/* process_image.h - GENERATED by wasmplc-toolchain/modkit/gen_layout.py. Do not edit by hand. */",
        "#ifndef WASMPLC_PROCESS_IMAGE_H",
        "#define WASMPLC_PROCESS_IMAGE_H",
        "#include <stdint.h>",
        "",
        "#define PI_RETAIN_MAGIC 0x57504C43u /* \"WPLC\" */",
        "",
        "typedef struct {",
    ]
    .map(str::to_owned)
    .to_vec();
    for f in pi_fields {
        lines.push(format!("    {}", c_field(f)));
    }
    lines.push(format!("}} process_image_t; /* {pi_size} bytes */"));
    lines.push(String::new());
    lines.push("typedef struct {".to_owned());
    for f in retain_fields {
        lines.push(format!("    {}", c_field(f)));
    }
    lines.push(format!("}} retain_t; /* {retain_size} bytes */"));
    lines.extend(
        [
            "",
            "extern process_image_t PI;",
            "extern retain_t RET;",
            "",
            "#endif /* WASMPLC_PROCESS_IMAGE_H */",
            "",
        ]
        .map(str::to_owned),
    );
    lines.join("\n")
}

/// process_image.c: the regions, and the exports that say where they are.
pub fn emit_c() -> &'static str {
    r#"/* process_image.c - GENERATED by wasmplc-toolchain/modkit/gen_layout.py. Do not edit by hand. */
#include "process_image.h"

#define WASM_EXPORT(name) __attribute__((export_name(name), visibility("default")))

process_image_t PI;
retain_t RET;

WASM_EXPORT("pi_offset") uint32_t pi_offset(void) { return (uint32_t)(uintptr_t)&PI; }
WASM_EXPORT("pi_size") uint32_t pi_size(void) { return (uint32_t)sizeof(PI); }
WASM_EXPORT("retain_offset") uint32_t retain_offset(void) { return (uint32_t)(uintptr_t)&RET; }
WASM_EXPORT("retain_size") uint32_t retain_size(void) { return (uint32_t)sizeof(RET); }
"#
}

/// One symbol, keys in the Python's order.
fn symbol(f: &Field, flags: Value) -> Result<Value, SpecError> {
    let mut entry = Map::new();
    for name in ["path", "type", "offset", "size"] {
        entry.insert(name.to_owned(), key(f, name)?.clone());
    }
    entry.insert("flags".to_owned(), flags);
    Ok(Value::Object(entry))
}

/// The wasmplc.symbols entries of both regions: the retain region's
/// carry the flag `retain`, and its magic word is no symbol.
pub fn emit_symbols(pi_fields: &[Field], retain_fields: &[Field]) -> Result<Vec<Value>, SpecError> {
    let mut symbols = Vec::new();
    for f in pi_fields {
        let flags = f
            .get("flags")
            .cloned()
            .unwrap_or_else(|| Value::Array(Vec::new()));
        symbols.push(symbol(f, flags)?);
    }
    for f in retain_fields {
        if key(f, "path")?.is_null() {
            continue; // the synthetic magic word - not a variable
        }
        let mut flags = match f.get("flags") {
            None => Vec::new(),
            Some(Value::Array(flags)) => flags.clone(),
            Some(other) => {
                return Err(SpecError::new(format!(
                    "{}: flags must be a list, not {}",
                    text_of(f, "path"),
                    python_repr(other)
                )))
            }
        };
        let retain = Value::from("retain");
        if !flags.contains(&retain) {
            flags.push(retain);
        }
        symbols.push(symbol(f, Value::Array(flags))?);
    }
    Ok(symbols)
}

/// What [`generate`] made: the regions' sizes and the symbols' count.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GenerateStats {
    pub pi_size: u64,
    pub retain_size: u64,
    pub symbol_count: usize,
}

/// Why [`generate`] made nothing: the spec, or the files it writes.
#[derive(Debug)]
pub enum GenerateError {
    Spec(SpecError),
    Io(std::io::Error),
}

impl fmt::Display for GenerateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GenerateError::Spec(e) => e.fmt(f),
            GenerateError::Io(e) => e.fmt(f),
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

/// `spec.get(name, [])`, a list of fields.
fn spec_fields(spec: &Map<String, Value>, name: &str) -> Result<Vec<Field>, SpecError> {
    match spec.get(name) {
        None => Ok(Vec::new()),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| {
                item.as_object().cloned().ok_or_else(|| {
                    SpecError::new(format!(
                        "{name}: each variable is an object, not {}",
                        python_repr(item)
                    ))
                })
            })
            .collect(),
        Some(other) => Err(SpecError::new(format!(
            "{name} must be a list, not {}",
            python_repr(other)
        ))),
    }
}

/// The spec made into OUT_DIR/{process_image.h, process_image.c,
/// identity.json, symbols.json}. The identity is the spec's, with `abi`
/// `wasmplc-0` unless it names one.
pub fn generate(spec: &Value, out_dir: &Path) -> Result<GenerateStats, GenerateError> {
    let spec = spec
        .as_object()
        .ok_or_else(|| SpecError::new(format!("a spec is an object, not {}", python_repr(spec))))?;
    let (pi_fields, pi_size) = layout_fields(&spec_fields(spec, "process_image")?)?;
    let (retain_fields, retain_size) = build_retain_layout(&spec_fields(spec, "retain")?)?;

    std::fs::create_dir_all(out_dir)?;
    std::fs::write(
        out_dir.join("process_image.h"),
        emit_header(&pi_fields, pi_size, &retain_fields, retain_size),
    )?;
    std::fs::write(out_dir.join("process_image.c"), emit_c())?;

    let mut identity = match spec.get("identity") {
        None => Map::new(),
        Some(Value::Object(identity)) => identity.clone(),
        Some(other) => {
            return Err(SpecError::new(format!(
                "identity must be an object, not {}",
                python_repr(other)
            ))
            .into())
        }
    };
    identity
        .entry("abi")
        .or_insert_with(|| Value::from("wasmplc-0"));
    std::fs::write(
        out_dir.join("identity.json"),
        dumps_with(&Value::Object(identity), Dumps::indented(2)) + "\n",
    )?;

    let symbols = emit_symbols(&pi_fields, &retain_fields)?;
    let symbol_count = symbols.len();
    std::fs::write(
        out_dir.join("symbols.json"),
        dumps_with(&Value::Array(symbols), Dumps::indented(2)) + "\n",
    )?;

    Ok(GenerateStats {
        pi_size,
        retain_size,
        symbol_count,
    })
}
