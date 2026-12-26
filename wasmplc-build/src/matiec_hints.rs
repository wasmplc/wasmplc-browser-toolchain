//! matiec_hints - one plain sentence after a matiec error that says WHAT
//! matiec refuses but not WHY (../matiec_hints.py). matiec's behaviour
//! stays (wasmplc-toolchain/wasmplc-build/MATIEC.md §7); the hint only says what it wants, in the
//! words of the person who wrote the declaration.
//!
//! Today there is one: a VAR block that mixes a located variable
//! (`AT %...`) with plain ones. CODESYS takes that; matiec refuses it with
//! "invalid variable(s) declaration" - or "invalid located variable
//! declaration", pointing at the plain line after the located one - and
//! neither message mentions blocks (florin, 2026-10-13: `temp_sp AT %MD0 :
//! REAL` added beside his other variables "failed to compile in matiec").
//!
//! Public API:
//! - [`MIXED_BLOCK`]: the sentence for a block mixing located and plain.
//! - [`hints`]`(diagnostics: &str, source_text: &str) -> Vec<String>`.

use std::sync::LazyLock;

use regex::Regex;

use crate::loop_check::{python_digit_value, python_splitlines};

// Python's `\s` is Unicode's space and the four ASCII separators
// (\x1c-\x1f), which Rust's `\s` leaves out: the patterns say both.

static ERROR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r":(\d+): error: (?:invalid variable\(s\) declaration|invalid located variable declaration)",
    )
    .expect("a valid pattern")
});
static BLOCK_START: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^[\s\x1c-\x1f]*VAR(?:_GLOBAL)?\b").expect("a valid pattern"));
static BLOCK_END: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^[\s\x1c-\x1f]*END_VAR\b").expect("a valid pattern"));
static DECLARATION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)^[\s\x1c-\x1f]*[A-Za-z_]\w*(?:[\s\x1c-\x1f]*,[\s\x1c-\x1f]*[A-Za-z_]\w*)*",
        r"[\s\x1c-\x1f]*(AT[\s\x1c-\x1f]+%[^\s\x1c-\x1f]+[\s\x1c-\x1f]*)?:"
    ))
    .expect("a valid pattern")
});

pub const MIXED_BLOCK: &str =
    "matiec takes a located variable (AT %...) only in a VAR block of its own, \
not beside plain variables - move it into a separate VAR ... END_VAR. \
(CODESYS takes both in one block; matiec does not.)";

/// Python's `int()` of a run of `\d` digits; None past what a line
/// number can be.
fn decimal_value(digits: &str) -> Option<usize> {
    digits.chars().try_fold(0usize, |value, digit| {
        value
            .checked_mul(10)?
            .checked_add(python_digit_value(digit)? as usize)
    })
}

/// The declaration lines of the VAR block holding line `index`, or None
/// when it is not inside one.
fn block_around(lines: &[String], index: usize) -> Option<&[String]> {
    let mut start = index;
    loop {
        if BLOCK_START.is_match(&lines[start]) {
            break;
        }
        if start != index && BLOCK_END.is_match(&lines[start]) {
            return None;
        }
        start = start.checked_sub(1)?;
    }
    let mut end = start + 1;
    while end < lines.len() && !BLOCK_END.is_match(&lines[end]) {
        end += 1;
    }
    Some(&lines[start + 1..end])
}

/// One sentence per kind of matiec error these hints explain, once each.
/// `source_text` is what matiec compiled - its line numbers are matiec's.
/// No line number of its own: matiec's `file:line:` above it is already
/// rewritten to the user's file, and a globals.gvl splice would make this
/// one wrong.
pub fn hints(diagnostics: &str, source_text: &str) -> Vec<String> {
    let lines = python_splitlines(source_text);
    let mut out: Vec<String> = Vec::new();
    for found in ERROR.captures_iter(diagnostics) {
        // Digits past any line there is are no line of the file.
        let Some(line) = decimal_value(&found[1]) else {
            continue;
        };
        if !(1..=lines.len()).contains(&line) {
            continue;
        }
        let Some(block) = block_around(&lines, line - 1) else {
            continue;
        };
        let mut has_located = false;
        let mut has_plain = false;
        for declaration in block.iter().filter_map(|line| DECLARATION.captures(line)) {
            if declaration.get(1).is_some() {
                has_located = true;
            } else {
                has_plain = true;
            }
        }
        if has_located && has_plain && !out.iter().any(|hint| hint == MIXED_BLOCK) {
            out.push(MIXED_BLOCK.to_owned());
        }
    }
    out
}
