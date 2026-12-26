//! matiec_values - the C that carries a value between matiec's own
//! variable and its place in a region, which holds the ABI's
//! representation (wasmplc-core/spec/abi.md §6). For most types the two are
//! one C type and the copy is an assignment; a duration, a date or a time
//! is matiec's seconds and nanoseconds on one side and IEC's 64-bit
//! nanoseconds on the other, and a STRING is matiec's length and body on
//! one side and zero-ended bytes on the other (matiec_values.h has the
//! conversions). Ported from ../matiec_values.py.
//!
//! Public API:
//! - `pub const INCLUDE: &str` - what a bridge includes to have the
//!   conversions.
//! - `pub fn copy_out(iec_type: &str, region_field: &str, access: &str) -> String`
//! - `pub fn copy_in(iec_type: &str, access: &str, region_field: &str) -> String`
//!
//! Also, `pub(crate)`, the Python text behaviour the other matiec modules
//! (matiec_symbols, matiec_tasks, matiec_retain, matiec_aux) read
//! matiec's output with: [`read_text`] (`Path.read_text()`, universal
//! newlines), [`splitlines`], [`strip`], [`split_whitespace`] and
//! [`python_int`]. They live here because this is the one module all
//! four already depend on.

use std::path::Path;

use wasmplc_modkit::gen_layout::is_time_type;

/// What a bridge includes to have the conversions.
pub const INCLUDE: &str = "#include \"matiec_values.h\"";

/// The program's variable `access` into the region.
pub fn copy_out(iec_type: &str, region_field: &str, access: &str) -> String {
    if is_time_type(iec_type) {
        return format!("{region_field} = wasmplc_ns_of({access});");
    }
    if iec_type == "STRING" {
        return format!("wasmplc_string_out({region_field}, &{access});");
    }
    format!("{region_field} = {access};")
}

/// The region's value into the program's variable `access`.
pub fn copy_in(iec_type: &str, access: &str, region_field: &str) -> String {
    if is_time_type(iec_type) {
        return format!("{access} = wasmplc_timespec_of({region_field});");
    }
    if iec_type == "STRING" {
        return format!("wasmplc_string_in(&{access}, {region_field});");
    }
    format!("{access} = {region_field};")
}

// --- Python's text behaviour, shared by the matiec modules ----------------

/// `str.isspace()` of one character: Unicode's White_Space and the four
/// ASCII separators \x1c-\x1f, which Rust's `char::is_whitespace` leaves
/// out.
pub(crate) fn is_python_space(c: char) -> bool {
    c.is_whitespace() || ('\x1c'..='\x1f').contains(&c)
}

/// A Python `re` pattern as Rust's `regex` takes it: Python's `\s` (in a
/// str pattern) is also \x1c-\x1f, so every `\s` - inside a class too,
/// where Rust takes a nested class - says both.
pub(crate) fn python_regex(pattern: &str) -> regex::Regex {
    regex::Regex::new(&pattern.replace(r"\s", r"[\s\x1c-\x1f]")).expect("a valid pattern")
}

/// `pattern.match(text, pos)`: a match that begins exactly at `pos`, the
/// text before it still seen by `\b`. A leftmost search from `pos` finds
/// the match at `pos` when there is one, preferring what Python's
/// backtracking prefers.
pub(crate) fn match_at<'t>(
    pattern: &regex::Regex,
    text: &'t str,
    pos: usize,
) -> Option<regex::Captures<'t>> {
    pattern
        .captures_at(text, pos)
        .filter(|found| found.get(0).is_some_and(|m| m.start() == pos))
}

/// `Path.read_text()`: UTF-8, with universal newlines - `\r\n` and a lone
/// `\r` read as `\n`.
pub(crate) fn read_text(path: &Path) -> std::io::Result<String> {
    let raw = std::fs::read_to_string(path)?;
    if !raw.contains('\r') {
        return Ok(raw);
    }
    Ok(raw.replace("\r\n", "\n").replace('\r', "\n"))
}

/// `str.splitlines()`: lines without their ends, which are `\n`, `\r`,
/// `\r\n`, \v, \f, \x1c-\x1e, \x85, U+2028 and U+2029.
pub(crate) fn splitlines(text: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let mut start = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        let is_end = matches!(
            c,
            '\n' | '\r'
                | '\x0b'
                | '\x0c'
                | '\x1c'
                | '\x1d'
                | '\x1e'
                | '\u{85}'
                | '\u{2028}'
                | '\u{2029}'
        );
        if !is_end {
            continue;
        }
        lines.push(&text[start..i]);
        let mut end = i + c.len_utf8();
        if c == '\r' {
            if let Some(&(_, '\n')) = chars.peek() {
                chars.next();
                end += 1;
            }
        }
        start = end;
    }
    if start < text.len() {
        lines.push(&text[start..]);
    }
    lines
}

/// `str.strip()`.
pub(crate) fn strip(text: &str) -> &str {
    text.trim_matches(is_python_space)
}

/// `str.split()` with no argument: runs of whitespace split, empties
/// dropped.
pub(crate) fn split_whitespace(text: &str) -> impl Iterator<Item = &str> {
    text.split(is_python_space).filter(|part| !part.is_empty())
}

/// `int(text)` of a decimal: surrounding whitespace, a sign and `_`
/// between digits allowed. None where Python raises ValueError. ASCII
/// digits only - Python also takes other scripts' digits, which nothing
/// matiec writes or reads holds (matiec refuses them before any of this
/// runs).
pub(crate) fn python_int(text: &str) -> Option<i128> {
    let text = strip(text);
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
    Some(if negative { -magnitude } else { magnitude })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_by_type() {
        assert_eq!(
            copy_out("TIME", "R->t", "P.t.value"),
            "R->t = wasmplc_ns_of(P.t.value);"
        );
        assert_eq!(
            copy_out("STRING", "R->s", "P.s.value"),
            "wasmplc_string_out(R->s, &P.s.value);"
        );
        assert_eq!(copy_out("INT", "R->i", "P.i.value"), "R->i = P.i.value;");
        assert_eq!(
            copy_in("DT", "P.t.value", "R->t"),
            "P.t.value = wasmplc_timespec_of(R->t);"
        );
        assert_eq!(
            copy_in("STRING", "P.s.value", "R->s"),
            "wasmplc_string_in(&P.s.value, R->s);"
        );
        assert_eq!(copy_in("REAL", "P.r.value", "R->r"), "P.r.value = R->r;");
    }

    #[test]
    fn python_text_behaviour() {
        assert_eq!(
            splitlines("a\r\nb\rc\n\nd\x1ce\n"),
            ["a", "b", "c", "", "d", "e"]
        );
        assert_eq!(splitlines(""), Vec::<&str>::new());
        assert_eq!(strip("\x1c a \t\n"), "a");
        assert_eq!(
            split_whitespace(" a  b\x1fc ").collect::<Vec<_>>(),
            ["a", "b", "c"]
        );
        assert_eq!(python_int(" 1_0 "), Some(10));
        assert_eq!(python_int("-3"), Some(-3));
        assert_eq!(python_int("1__0"), None);
        assert_eq!(python_int(""), None);
    }
}
