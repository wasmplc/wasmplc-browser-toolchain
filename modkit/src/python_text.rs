//! Text as Python writes it: `json.dumps`, `repr()` of a string and of a
//! float.
//!
//! The toolchain was Python, and what it wrote is in modules already built,
//! in tests and in the messages people read: a module's custom sections
//! (`json.dumps(symbols)`), generated C and ST (`f"{x}"` of a float), and
//! errors that name what they refuse (`f"{name!r}"`). Written the same
//! way, a module the Rust toolchain builds is byte for byte the one the
//! Python one built - which is how the port is checked - and nothing a
//! person reads changes. serde_json alone writes JSON another way: no
//! space after `,` and `:`, non-ASCII left as it is, floats without an
//! exponent.

use serde_json::Value;
use std::fmt::Write as _;

/// How `json.dumps` is asked to write: its `indent`, `ensure_ascii` and
/// `sort_keys` arguments. The default is `json.dumps(value)`'s.
#[derive(Clone, Copy, Debug)]
pub struct Dumps {
    /// `indent=`: `None` writes everything on one line, with `", "` and
    /// `": "` between items; `Some(n)` writes one item a line, indented
    /// by `n` spaces a level, with `","` and `": "`.
    pub indent: Option<usize>,
    /// `ensure_ascii=` (Python's default: true) - everything outside
    /// printable ASCII written as `\uXXXX`.
    pub ensure_ascii: bool,
    /// `sort_keys=` (default false): an object's keys in code-point order.
    pub sort_keys: bool,
}

impl Default for Dumps {
    fn default() -> Self {
        Dumps {
            indent: None,
            ensure_ascii: true,
            sort_keys: false,
        }
    }
}

impl Dumps {
    /// `json.dumps(value, indent=n)`.
    pub fn indented(n: usize) -> Self {
        Dumps {
            indent: Some(n),
            ..Dumps::default()
        }
    }
}

/// `json.dumps(value)`.
pub fn dumps(value: &Value) -> String {
    dumps_with(value, Dumps::default())
}

/// `json.dumps(value, **how)`.
pub fn dumps_with(value: &Value, how: Dumps) -> String {
    let mut out = String::new();
    write_value(&mut out, value, how, 0);
    out
}

fn newline(out: &mut String, how: Dumps, level: usize) {
    if let Some(n) = how.indent {
        out.push('\n');
        out.extend(std::iter::repeat_n(' ', n * level));
    }
}

fn write_value(out: &mut String, value: &Value, how: Dumps, level: usize) {
    let item_separator = if how.indent.is_some() { "," } else { ", " };
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => {
            if let Some(f) = n.as_f64().filter(|_| n.is_f64()) {
                out.push_str(&json_float(f));
            } else {
                out.push_str(&n.to_string());
            }
        }
        Value::String(s) => write_json_string(out, s, how.ensure_ascii),
        Value::Array(items) => {
            if items.is_empty() {
                out.push_str("[]");
                return;
            }
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push_str(item_separator);
                }
                newline(out, how, level + 1);
                write_value(out, item, how, level + 1);
            }
            newline(out, how, level);
            out.push(']');
        }
        Value::Object(map) => {
            if map.is_empty() {
                out.push_str("{}");
                return;
            }
            let mut entries: Vec<(&String, &Value)> = map.iter().collect();
            if how.sort_keys {
                entries.sort_by(|a, b| a.0.cmp(b.0));
            }
            out.push('{');
            for (i, (key, item)) in entries.into_iter().enumerate() {
                if i > 0 {
                    out.push_str(item_separator);
                }
                newline(out, how, level + 1);
                write_json_string(out, key, how.ensure_ascii);
                out.push_str(": ");
                write_value(out, item, how, level + 1);
            }
            newline(out, how, level);
            out.push('}');
        }
    }
}

/// A string as `json.dumps` writes it: `"` around, `\"`, `\\`, `\n`, `\r`,
/// `\t`, `\b`, `\f` by name, any other control character as `\u00XX`; and
/// with `ensure_ascii`, everything outside space..`~` (DEL included) as
/// `\uXXXX`, above the BMP as a surrogate pair.
pub fn write_json_string(out: &mut String, s: &str, ensure_ascii: bool) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c if ensure_ascii && !(' '..='~').contains(&c) => {
                let mut units = [0u16; 2];
                for unit in c.encode_utf16(&mut units) {
                    let _ = write!(out, "\\u{unit:04x}");
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// A float as `json.dumps` writes it: `repr()`, but `NaN`, `Infinity`,
/// `-Infinity` for what has no number.
pub fn json_float(f: f64) -> String {
    if f.is_nan() {
        "NaN".into()
    } else if f.is_infinite() {
        if f > 0.0 { "Infinity" } else { "-Infinity" }.into()
    } else {
        float_repr(f)
    }
}

/// `repr(f)` - also `str(f)` and `f"{f}"`: the shortest digits that read
/// back as `f`, positional when the decimal exponent is from -4 to 15
/// (`1e-04` is `0.0001`, always with a `.0` when whole), and otherwise
/// `d.ddde+XX` with at least two exponent digits (`1e+16`, `1.5e-05`).
pub fn float_repr(f: f64) -> String {
    if f.is_nan() {
        return "nan".into();
    }
    if f.is_infinite() {
        return if f > 0.0 { "inf" } else { "-inf" }.into();
    }
    if f == 0.0 {
        return if f.is_sign_negative() { "-0.0" } else { "0.0" }.into();
    }
    // Rust's `{:e}` is the shortest round-trip digits: "1.5e-5", "-3e16".
    let sci = format!("{f:e}");
    let (mantissa, exponent) = sci.split_once('e').expect("{:e} has an e");
    let exponent: i32 = exponent.parse().expect("{:e}'s exponent is a number");
    let (sign, mantissa) = match mantissa.strip_prefix('-') {
        Some(rest) => ("-", rest),
        None => ("", mantissa),
    };
    let digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    if (-4..16).contains(&exponent) {
        let point = exponent + 1; // digits before the decimal point
        let body = if point <= 0 {
            format!("0.{}{digits}", "0".repeat((-point) as usize))
        } else if point as usize >= digits.len() {
            format!("{digits}{}.0", "0".repeat(point as usize - digits.len()))
        } else {
            let (whole, fraction) = digits.split_at(point as usize);
            format!("{whole}.{fraction}")
        };
        format!("{sign}{body}")
    } else {
        let (first, rest) = digits.split_at(1);
        let fraction = if rest.is_empty() {
            String::new()
        } else {
            format!(".{rest}")
        };
        let exponent_sign = if exponent < 0 { '-' } else { '+' };
        format!(
            "{sign}{first}{fraction}e{exponent_sign}{:02}",
            exponent.abs()
        )
    }
}

/// `repr(s)` of a string: in `'` quotes, or in `"` when it holds a `'` and
/// no `"`; `\\`, the quote used, `\n`, `\r`, `\t` escaped, any other
/// character Python does not print as `\xNN`, `\uNNNN` or `\UNNNNNNNN`.
/// What is printable is what `str.isprintable()` says, which this takes
/// as: not a control or format character, not a separator other than the
/// ASCII space, not unassigned. For the names and paths a message quotes
/// that is all of them but the C0/C1 controls, DEL and the few
/// separators and format characters listed here.
pub fn str_repr(s: &str) -> String {
    let quote = if s.contains('\'') && !s.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::with_capacity(s.len() + 2);
    out.push(quote);
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c if !is_printable(c) => {
                let code = c as u32;
                if code < 0x100 {
                    let _ = write!(out, "\\x{code:02x}");
                } else if code < 0x10000 {
                    let _ = write!(out, "\\u{code:04x}");
                } else {
                    let _ = write!(out, "\\U{code:08x}");
                }
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

/// `repr()` of a list of strings: `['a', 'b']`.
pub fn str_list_repr<S: AsRef<str>>(items: &[S]) -> String {
    let parts: Vec<String> = items.iter().map(|s| str_repr(s.as_ref())).collect();
    format!("[{}]", parts.join(", "))
}

/// `repr(value)` of the Python value the JSON is.
pub fn python_repr(value: &Value) -> String {
    match value {
        Value::Null => "None".to_owned(),
        Value::Bool(true) => "True".to_owned(),
        Value::Bool(false) => "False".to_owned(),
        Value::Number(n) => match n.as_f64().filter(|_| n.is_f64()) {
            Some(f) => float_repr(f),
            None => n.to_string(),
        },
        Value::String(s) => str_repr(s),
        Value::Array(items) => format!(
            "[{}]",
            items.iter().map(python_repr).collect::<Vec<_>>().join(", ")
        ),
        Value::Object(map) => format!(
            "{{{}}}",
            map.iter()
                .map(|(k, v)| format!("{}: {}", str_repr(k), python_repr(v)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// `str.isprintable()` for one character, closely enough for the text a
/// toolchain quotes (see [`str_repr`]).
fn is_printable(c: char) -> bool {
    let code = c as u32;
    if code < 0x20 || (0x7f..=0xa0).contains(&code) {
        return false; // C0, DEL, C1, NO-BREAK SPACE (a separator)
    }
    !matches!(
        code,
        0xad                // SOFT HYPHEN (format)
        | 0x600..=0x605     // Arabic number signs (format)
        | 0x61c | 0x6dd | 0x70f | 0x180e
        | 0x1680            // OGHAM SPACE MARK
        | 0x2000..=0x200f   // spaces, ZW joiners, marks
        | 0x2028..=0x202f   // line/paragraph separators, embeddings, NNBSP
        | 0x205f..=0x206f   // MMSP, invisible operators, deprecated format
        | 0x3000            // IDEOGRAPHIC SPACE
        | 0xd800..=0xdfff   // surrogates
        | 0xfeff            // BOM / ZWNBSP
        | 0xfff9..=0xfffb   // interlinear annotation
        | 0xfffe | 0xffff
        | 0xe000..=0xf8ff   // private use
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn dumps_writes_one_line_with_python_separators() {
        let v = json!({"a": [1, 2.5, "x"], "b": null, "c": true, "d": {}, "e": []});
        assert_eq!(
            dumps(&v),
            r#"{"a": [1, 2.5, "x"], "b": null, "c": true, "d": {}, "e": []}"#
        );
    }

    #[test]
    fn dumps_indented_has_no_space_before_the_newline() {
        let v = json!({"a": [1, {"b": 2}], "c": []});
        assert_eq!(
            dumps_with(&v, Dumps::indented(2)),
            "{\n  \"a\": [\n    1,\n    {\n      \"b\": 2\n    }\n  ],\n  \"c\": []\n}"
        );
    }

    #[test]
    fn dumps_escapes_as_python_does() {
        let v = json!("a\"b\\c\nd\u{1}e\u{7f}é😀");
        assert_eq!(dumps(&v), r#""a\"b\\c\nd\u0001e\u007f\u00e9\ud83d\ude00""#);
        let wide = Dumps {
            ensure_ascii: false,
            ..Dumps::default()
        };
        assert_eq!(dumps_with(&v, wide), "\"a\\\"b\\\\c\\nd\\u0001e\u{7f}é😀\"");
    }

    #[test]
    fn dumps_keeps_insertion_order_unless_sorted() {
        let v = json!({"z": 1, "a": 2});
        assert_eq!(dumps(&v), r#"{"z": 1, "a": 2}"#);
        let sorted = Dumps {
            sort_keys: true,
            ..Dumps::default()
        };
        assert_eq!(dumps_with(&v, sorted), r#"{"a": 2, "z": 1}"#);
    }

    #[test]
    fn floats_read_as_python_repr() {
        for (f, text) in [
            (1.0, "1.0"),
            (-2.5, "-2.5"),
            (0.1, "0.1"),
            (0.0001, "0.0001"),
            (0.00001, "1e-05"),
            (1.5e-5, "1.5e-05"),
            (1e15, "1000000000000000.0"),
            (1e16, "1e+16"),
            (1.2345e20, "1.2345e+20"),
            (123456789.125, "123456789.125"),
            (-0.0, "-0.0"),
            (3.4028234663852886e38, "3.4028234663852886e+38"),
            (1e-310, "1e-310"),
        ] {
            assert_eq!(float_repr(f), text, "{f:e}");
        }
        assert_eq!(json_float(f64::NAN), "NaN");
        assert_eq!(json_float(f64::NEG_INFINITY), "-Infinity");
        assert_eq!(dumps(&json!(1e16)), "1e+16");
    }

    #[test]
    fn strings_read_as_python_repr() {
        assert_eq!(str_repr("abc"), "'abc'");
        assert_eq!(str_repr("it's"), "\"it's\"");
        assert_eq!(str_repr("both ' and \""), "'both \\' and \"'");
        assert_eq!(str_repr("a\\b\n\t\u{1}\u{7f}"), "'a\\\\b\\n\\t\\x01\\x7f'");
        assert_eq!(str_repr("é\u{a0}\u{200b}"), "'é\\xa0\\u200b'");
        assert_eq!(str_list_repr(&["a", "b"]), "['a', 'b']");
        assert_eq!(str_list_repr::<&str>(&[]), "[]");
    }
}
