//! eds_import - turn a CANopen EDS (CiA306, INI format) into a WasmPLC
//! device descriptor (`wasmplc/v0`, `type: io-module`, `driver: canopen`);
//! spec/canopen.md §1/§6, spec/catalog-editing.md §4 (../eds_import.py).
//!
//! The "add an EDS to the device repository" step, done as tooling rather
//! than GUI - the same pattern CODESYS uses. The EDS's *default* PDO
//! mapping is used verbatim (remapping is a later increment,
//! spec/canopen.md §2): each mapped application object becomes a `pdo`
//! entry - an RxPDO object (master to slave) is an `output` from the
//! logic's point of view, a TxPDO object (slave to master) an `input`.
//!
//! The server's own copy is server/src/eds.rs (its `/catalog/import/eds`),
//! which this file's reader is taken from; nothing in the toolchain calls
//! this module but its tests - it is the offline tool.
//!
//! The file is read as Python's `configparser` read it (RawConfigParser,
//! `strict=False`, `;` full-line comments, `=` only), because what a
//! vendor's file means was decided by that reader: `;` starts a comment
//! only at the start of a line, a line indented deeper than its key
//! continues the value, a section met again adds to the first, and the
//! keys of a section `[DEFAULT]` are in every section.
//!
//! Public API:
//! - [`EdsError`]: what `configparser` raised (a file with no section
//!   header, or lines it could not read); `Display` is its message.
//! - [`Pdo`] `{name, index, subindex, length_bits, direction}` and
//!   [`EdsInfo`] `{id, manufacturer, board, description, vendor_id,
//!   product_code, revision, pdos, dropped_padding}`: the Python's dicts.
//! - [`extract`]`(text) -> Result<EdsInfo, EdsError>`: identity + the
//!   flattened default PDO map.
//! - [`to_descriptor`]`(text, override_id: Option<&str>) ->
//!   Result<(String, String), EdsError>`: (id, descriptor YAML).
//!
//! The Python's CLI (`python eds_import.py board.eds [-o out.yaml] [--id
//! vendor.board]`) is not ported: no binary of this crate is that tool.

use serde_json::Value;
use wasmplc_modkit::python_text::{dumps_with, str_repr, Dumps};

use crate::loop_check::python_digit_value;

/// What `configparser` raised while reading the EDS, in its words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EdsError(pub String);

impl std::fmt::Display for EdsError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for EdsError {}

/// One section: its keys as the file spells them, in the order first met,
/// each with the lines of its value.
type Section = Vec<(String, Vec<String>)>;

/// What Python counts as space around a text: Unicode's, and the four
/// separators of ASCII (file, group, record, unit) with it.
fn is_space(character: char) -> bool {
    character.is_whitespace() || matches!(character, '\x1c'..='\x1f')
}

struct Read {
    /// Every section but `DEFAULT`, by name, in the order first met.
    sections: Vec<(String, Section)>,
    defaults: Section,
}

/// Where the line being read belongs.
#[derive(Clone, Copy)]
enum Within {
    Nothing,
    Defaults,
    Section(usize),
}

fn section_of(read: &mut Read, within: Within) -> Option<&mut Section> {
    match within {
        Within::Nothing => None,
        Within::Defaults => Some(&mut read.defaults),
        Within::Section(at) => Some(&mut read.sections[at].1),
    }
}

/// Reads the file, or says why it is none in the words of `configparser`.
fn read(text: &str) -> Result<Read, String> {
    let mut read = Read {
        sections: Vec::new(),
        defaults: Vec::new(),
    };
    let mut within = Within::Nothing;
    // The key whose value a deeper line would continue, and how deep the
    // key's own line was.
    let mut key_at: Option<usize> = None;
    let mut indent_of_key = 0;
    let mut not_understood: Vec<(usize, &str)> = Vec::new();
    for (number, line) in text.split_inclusive('\n').enumerate() {
        let number = number + 1;
        let clean = line.trim_matches(is_space);
        if clean.is_empty() || clean.starts_with(';') {
            // An empty line inside a value is a line of the value; a
            // comment is not.
            if let (true, Some(at)) = (clean.is_empty(), key_at) {
                if let Some(section) = section_of(&mut read, within) {
                    section[at].1.push(String::new());
                }
            }
            continue;
        }
        let indent = line.chars().take_while(|c| is_space(*c)).count();
        if let (Some(at), true) = (key_at, indent > indent_of_key) {
            if let Some(section) = section_of(&mut read, within) {
                section[at].1.push(clean.to_owned());
                continue;
            }
        }
        indent_of_key = indent;
        // A header is `[`, anything, and the LAST `]` of the line.
        let header = clean
            .strip_prefix('[')
            .and_then(|rest| rest.rfind(']').map(|end| &rest[..end]))
            .filter(|name| !name.is_empty());
        if let Some(name) = header {
            within = if let Some(at) = read.sections.iter().position(|(known, _)| known == name) {
                Within::Section(at)
            } else if name == "DEFAULT" {
                Within::Defaults
            } else {
                read.sections.push((name.to_owned(), Vec::new()));
                Within::Section(read.sections.len() - 1)
            };
            key_at = None;
            continue;
        }
        let Some(section) = section_of(&mut read, within) else {
            return Err(format!(
                "File contains no section headers.\nfile: '<string>', line: {number}\n{}",
                str_repr(line)
            ));
        };
        let Some((key, value)) = clean.split_once('=') else {
            not_understood.push((number, line));
            continue;
        };
        let key = key.trim_end_matches(is_space);
        if key.is_empty() {
            not_understood.push((number, line));
        }
        let value = vec![value.trim_matches(is_space).to_owned()];
        key_at = Some(match section.iter().position(|(known, _)| known == key) {
            Some(at) => {
                section[at].1 = value;
                at
            }
            None => {
                section.push((key.to_owned(), value));
                section.len() - 1
            }
        });
    }
    if !not_understood.is_empty() {
        let mut said = "Source contains parsing errors: '<string>'".to_owned();
        for (number, line) in not_understood {
            said.push_str(&format!("\n\t[line {number:2}]: {}", str_repr(line)));
        }
        return Err(said);
    }
    Ok(read)
}

/// The file, asked for a key of a section without regard to how either is
/// capitalised: tools differ (`1A00`, `1a00`).
struct Eds {
    read: Read,
    /// Each section's name in capitals, with where the first so named is.
    by_capitals: Vec<(String, usize)>,
}

impl Eds {
    fn of(text: &str) -> Result<Self, String> {
        let read = read(text)?;
        let mut by_capitals: Vec<(String, usize)> = Vec::new();
        for (at, (name, _)) in read.sections.iter().enumerate() {
            let capitals = name.to_uppercase();
            if !by_capitals.iter().any(|(known, _)| *known == capitals) {
                by_capitals.push((capitals, at));
            }
        }
        Ok(Self { read, by_capitals })
    }

    /// The value of `key` in `section`: the section's own first, then
    /// what `[DEFAULT]` has that the section does not.
    fn get(&self, section: &str, key: &str) -> Option<String> {
        let capitals = section.to_uppercase();
        let (_, at) = self
            .by_capitals
            .iter()
            .find(|(known, _)| *known == capitals)?;
        let own = &self.read.sections[*at].1;
        let key = key.to_lowercase();
        let inherited = self
            .read
            .defaults
            .iter()
            .filter(|(name, _)| !own.iter().any(|(known, _)| known == name));
        // A key the section has is answered with what `[DEFAULT]` says of
        // it never; one it has under two spellings, with the first.
        own.iter()
            .chain(inherited)
            .find(|(name, _)| name.to_lowercase() == key)
            .map(|(_, lines)| lines.join("\n").trim_end_matches(is_space).to_owned())
    }

    fn number(&self, section: &str, key: &str) -> i128 {
        self.get(section, key)
            .and_then(|value| whole_number(&value))
            .unwrap_or(0)
    }
}

/// Digits of `radix`, one underscore allowed between two of them.
fn digits(text: &str, radix: u32) -> Option<i128> {
    if text.is_empty() || text.starts_with('_') || text.ends_with('_') || text.contains("__") {
        return None;
    }
    let mut value: i128 = 0;
    for digit in text.chars().filter(|c| *c != '_') {
        // Python's int() reads a decimal digit of any script as its ASCII
        // one, in any base ('0x\u0664' is 4); letters only in ASCII.
        let digit_value = digit
            .to_digit(radix)
            .or_else(|| python_digit_value(digit).filter(|value| *value < radix))?;
        value = value
            .checked_mul(radix.into())?
            .checked_add(digit_value.into())?;
    }
    Some(value)
}

/// A whole number of an EDS: `0x...`, or decimal with a sign if it likes.
/// None for what is neither, and for nothing at all.
fn whole_number(value: &str) -> Option<i128> {
    let value = value.trim_matches(is_space);
    if value.len() >= 2 && value.is_char_boundary(2) && value[..2].eq_ignore_ascii_case("0x") {
        let after = &value[2..];
        return digits(after.strip_prefix('_').unwrap_or(after), 16);
    }
    match value.strip_prefix('-') {
        Some(rest) => digits(rest, 10).map(|number| -number),
        None => digits(value.strip_prefix('+').unwrap_or(value), 10),
    }
}

/// A number in hexadecimal, zeros before it up to `width` characters, the
/// sign of a negative one counted among them.
fn hexadecimal(number: i128, width: usize) -> String {
    if number < 0 {
        format!("-{:0>1$x}", number.unsigned_abs(), width.saturating_sub(1))
    } else {
        format!("{number:0>width$x}")
    }
}

/// A text as a name may be made of it: small letters and digits, an
/// underscore for each run of anything else, none at either end.
fn as_a_name(text: Option<&str>) -> String {
    let mut name = String::new();
    for character in text
        .unwrap_or_default()
        .trim_matches(is_space)
        .to_lowercase()
        .chars()
    {
        if character.is_ascii_lowercase() || character.is_ascii_digit() {
            name.push(character);
        } else if !name.ends_with('_') {
            name.push('_');
        }
    }
    name.trim_matches('_').to_owned()
}

/// A YAML double-quoted scalar. JSON's string syntax is a subset of it,
/// so `json.dumps` writes one with every escape done - and a string from a
/// vendor's file is always quoted, so `NO` or `0x10` in a product name
/// stays text.
fn yaml_quoted(text: &str) -> String {
    dumps_with(
        &Value::from(text),
        Dumps {
            ensure_ascii: false,
            ..Dumps::default()
        },
    )
}

/// One mapped application object of the default PDO map.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pdo {
    pub name: String,
    pub index: i128,
    pub subindex: i128,
    pub length_bits: i128,
    pub direction: &'static str,
}

/// Structured view of the EDS: identity + the flattened default PDO map.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EdsInfo {
    pub id: String,
    pub manufacturer: String,
    pub board: String,
    pub description: String,
    pub vendor_id: i128,
    pub product_code: i128,
    pub revision: i128,
    pub pdos: Vec<Pdo>,
    pub dropped_padding: usize,
}

/// CiA301 PDO mapping-parameter ranges, and what each direction means to
/// the logic. RxPDO = master to slave = the logic drives it = output;
/// TxPDO = slave to master = the logic reads it = input.
const MAP_RANGES: [(i128, i128, &str); 2] = [(0x1600, 0x17FF, "output"), (0x1A00, 0x1BFF, "input")];

/// Objects below the manufacturer/device-profile area (>= 0x2000) that
/// appear in a mapping are dummy/padding entries (0x0002-0x0007 dummy
/// types, comm objects 0x1xxx) - reserved bits, not channels. Skipped (but
/// their bit width still counts toward the PDO length, which the driver
/// derives from the mapping, not from this channel list).
const FIRST_APP_INDEX: i128 = 0x2000;

/// A channel-ish name for a mapped object: prefer the object's own
/// ParameterName, then the sub-object's, then a generated fallback.
/// De-duplicated so two objects can't collide on one name.
fn pdo_name(
    eds: &Eds,
    object_index: i128,
    object_sub: i128,
    direction: &str,
    used: &[Pdo],
) -> String {
    let base = eds.get(&format!("{object_index:04X}"), "ParameterName");
    let sub = eds.get(
        &format!("{object_index:04X}sub{object_sub}"),
        "ParameterName",
    );
    // Generic sub names ("Value", "Support") carry no signal - prefer the
    // base.
    let candidate = [base, sub]
        .iter()
        .map(|name| as_a_name(name.as_deref()))
        .find(|name| !name.is_empty())
        .unwrap_or_else(|| format!("{direction}_{object_index:04x}_{object_sub:02x}"));
    let mut name = candidate.clone();
    let mut next = 2;
    while used.iter().any(|pdo| pdo.name == name) {
        name = format!("{candidate}_{next}");
        next += 1;
    }
    name
}

/// Structured view of the EDS: identity + the flattened default PDO map.
pub fn extract(text: &str) -> Result<EdsInfo, EdsError> {
    let eds = Eds::of(text).map_err(EdsError)?;
    let said = |section: &str, key: &str| {
        let value = eds.get(section, key).unwrap_or_default();
        value.trim_matches(is_space).to_owned()
    };
    let vendor_name = said("DeviceInfo", "VendorName");
    let product_name = said("DeviceInfo", "ProductName");
    let vendor_id = eds.number("1018sub1", "DefaultValue");
    let product_code = eds.number("1018sub2", "DefaultValue");
    let revision = eds.number("1018sub3", "DefaultValue");

    // Find the mapping-parameter objects actually present, in range order.
    // Derive the base index from any section - the bare object ("1600") or
    // one of its sub-entries ("1600sub1") - since some EDS omit the bare
    // section.
    let mut map_bases: Vec<(i128, &str)> = Vec::new();
    for (capitals, _) in &eds.by_capitals {
        let (index, rest) = match capitals.char_indices().nth(4) {
            Some((at, _)) => capitals.split_at(at),
            None => (capitals.as_str(), ""),
        };
        let is_hexadecimal = |text: &str| text.chars().all(|c| matches!(c, '0'..='9' | 'A'..='F'));
        let is_an_object = index.len() == 4
            && is_hexadecimal(index)
            && (rest.is_empty()
                || rest
                    .strip_prefix("SUB")
                    .is_some_and(|sub| !sub.is_empty() && is_hexadecimal(sub)));
        if !is_an_object {
            continue;
        }
        let index = i128::from_str_radix(index, 16).unwrap_or_default();
        for (low, high, direction) in MAP_RANGES {
            if (low..=high).contains(&index) && !map_bases.iter().any(|(known, _)| *known == index)
            {
                map_bases.push((index, direction));
            }
        }
    }
    map_bases.sort_unstable();

    let mut pdos: Vec<Pdo> = Vec::new();
    let mut dropped_padding = 0;
    for (base, direction) in map_bases {
        let section = format!("{base:04X}");
        let count = eds.number(&format!("{section}sub0"), "DefaultValue");
        // Sub-entries 1 to the count, `{section}sub{n}` with n in decimal
        // as the Python asked for them - of which only those the file has
        // a section for say anything: asked for by what is there, so a
        // count of four thousand million is not walked.
        let mut entries: Vec<i128> = eds
            .by_capitals
            .iter()
            .filter_map(|(capitals, _)| {
                capitals.strip_prefix(section.as_str())?.strip_prefix("SUB")
            })
            .filter(|sub| !sub.starts_with('0') && sub.chars().all(|c| c.is_ascii_digit()))
            .filter_map(|sub| sub.parse().ok())
            .filter(|sub| (1..=count).contains(sub))
            .collect();
        entries.sort_unstable();
        entries.dedup();
        for entry in entries {
            let raw = eds.number(&format!("{section}sub{entry}"), "DefaultValue");
            if raw == 0 {
                continue;
            }
            let object_index = (raw >> 16) & 0xFFFF;
            let object_sub = (raw >> 8) & 0xFF;
            let length_bits = raw & 0xFF;
            if object_index < FIRST_APP_INDEX {
                dropped_padding += 1; // dummy/padding, not a channel
                continue;
            }
            let name = pdo_name(&eds, object_index, object_sub, direction, &pdos);
            pdos.push(Pdo {
                name,
                index: object_index,
                subindex: object_sub,
                length_bits,
                direction,
            });
        }
    }

    let vendor_slug = as_a_name(Some(&vendor_name));
    let mut product_slug = as_a_name(Some(&product_name));
    if product_slug.is_empty() {
        product_slug = if product_code != 0 {
            format!("device{}", hexadecimal(product_code, 0))
        } else {
            "slave".to_owned()
        };
    }
    // A DESCRIPTOR ID IS TWO HALVES (catalog/README.md, 2026-09-10), and
    // this importer had them apart already. `unknown` when the EDS names no
    // vendor: the manufacturer half is required, and a made-up-looking
    // value the operator will notice and fix beats a descriptor that will
    // not save.
    let manufacturer = if vendor_slug.is_empty() {
        "unknown".to_owned()
    } else {
        vendor_slug
    };
    let id = format!("{manufacturer}.{product_slug}");
    let description = if !vendor_name.is_empty() {
        format!("{product_name} ({vendor_name})")
    } else if !product_name.is_empty() {
        product_name
    } else {
        "CANopen slave".to_owned()
    };

    Ok(EdsInfo {
        id,
        manufacturer,
        board: product_slug,
        description,
        vendor_id,
        product_code,
        revision,
        pdos,
        dropped_padding,
    })
}

/// (id, descriptor YAML). The YAML is hand-formatted (with comments) to
/// match the catalog's own style - written as text rather than through a
/// YAML library.
pub fn to_descriptor(text: &str, override_id: Option<&str>) -> Result<(String, String), EdsError> {
    let info = extract(text)?;
    let mut descriptor_id = override_id
        .filter(|wanted| !wanted.is_empty())
        .map_or_else(|| info.id.clone(), str::to_owned);
    // An override names the WHOLE id, so it is split back into the halves
    // the descriptor declares - the file is the two fields, the id is what
    // they compose to, and only one of those is a place to put a fact.
    let (mut manufacturer, mut board) = match descriptor_id.split_once('.') {
        Some((manufacturer, board)) => (manufacturer.to_owned(), board.to_owned()),
        None => (descriptor_id.clone(), String::new()),
    };
    if board.is_empty() {
        (manufacturer, board) = ("unknown".to_owned(), descriptor_id.clone());
        descriptor_id = format!("{manufacturer}.{board}");
    }

    let mut out: Vec<String> = vec![
        // The type is the TEXT's to declare (2026-09-11) - the importer
        // says what it is building rather than leaving it to whichever
        // directory or URL the result is later saved through.
        "type: io-module".into(),
        "schema: wasmplc/v0".into(),
        String::new(),
        "# Imported from a CANopen EDS by toolchain/eds_import.py".into(),
        "# (spec/canopen.md §1). Review before saving - vendor EDS files vary.".into(),
        "identity:".into(),
        format!("  manufacturer: {}", yaml_quoted(&manufacturer)),
        format!("  id: {}", yaml_quoted(&board)),
        format!("  description: {}", yaml_quoted(&info.description)),
        "  bus: can".into(),
        "  driver: canopen".into(),
        String::new(),
        "# CANopen identity (object 0x1018) - verified against the slave over SDO".into(),
        "# at commissioning (spec/canopen.md §4). 0 means the EDS left it blank.".into(),
        "canopen:".into(),
        format!("  vendor_id: 0x{}", hexadecimal(info.vendor_id, 8)),
        format!("  product_code: 0x{}", hexadecimal(info.product_code, 8)),
        format!("  revision: 0x{}", hexadecimal(info.revision, 8)),
        String::new(),
        "params:".into(),
        "  node_id:".into(),
        "    type: u7".into(),
        "    default: 0x01".into(),
        "    range: [0x01, 0x7F]   # CANopen node-id, low 7 bits of the COB-ID".into(),
        String::new(),
    ];
    if info.pdos.is_empty() {
        out.extend([
            "# The EDS declared no active PDO mappings (every mapping object had a".into(),
            "# zero sub-index count). Add pdo entries by hand, or re-check the EDS.".into(),
            String::new(),
        ]);
    } else {
        out.extend([
            "# One entry per mapped application object in the EDS default PDO map".into(),
            "# (RxPDO -> output, TxPDO -> input). Remapping is a later increment.".into(),
            "pdo:".into(),
        ]);
        for pdo in &info.pdos {
            out.extend([
                format!("  - name: {}", yaml_quoted(&pdo.name)),
                format!("    index: 0x{}", hexadecimal(pdo.index, 4)),
                format!("    subindex: 0x{}", hexadecimal(pdo.subindex, 2)),
                format!("    length_bits: {}", pdo.length_bits),
                format!("    direction: {}", pdo.direction),
            ]);
        }
        out.push(String::new());
    }
    out.extend([
        "refresh:".into(),
        "  default_rate_hz: 100   # cyclic PDO exchange rate; SDO traffic is commissioning-time only"
            .into(),
        String::new(),
        "diagnostics:".into(),
        "  provides: [comm_ok, last_update_age, nmt_state]".into(),
        String::new(),
    ]);
    Ok((descriptor_id, out.join("\n")))
}
