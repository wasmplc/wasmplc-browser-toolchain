//! project_globals - a project's plain global variables: `globals.gvl`,
//! CODESYS's GVL (spec/io-tags.md §7). Ported from ../project_globals.py,
//! function for function.
//!
//! The file is IEC text and nothing else: `VAR_GLOBAL ... END_VAR` blocks,
//! optionally `CONSTANT` or `RETAIN`, exactly as they would sit inside a
//! CONFIGURATION. IEC puts globals in the CONFIGURATION, and a project's
//! CONFIGURATION is generated from wasmplc.json (spec/task-config.md), so
//! the globals need a file of their own - the build splices it into the
//! CONFIGURATION on its temp copy of the source, the way io_map.json's
//! `VAR_GLOBAL` block already is (project_io), and gives every POU that
//! uses one its `VAR_EXTERNAL` (project_io::splice_external_blocks). The
//! user declares a global once and uses it by name anywhere.
//!
//! What it refuses, each with the file's own line number:
//!
//! - anything outside a `VAR_GLOBAL` block - the file is declarations only;
//! - an `AT` address - an address is I/O, and I/O has one home, the I/O map;
//! - a name the I/O map already uses, or one declared twice;
//! - `PERSISTENT` / `NON_RETAIN`, which nothing here implements;
//! - a `STRING[n]` or an unnamed `ARRAY[..] OF`, which matiec cannot share
//!   between a global and its `VAR_EXTERNAL` (a named array type can be).
//!
//! matiec reads ONE file (no `{#include}` inside a CONFIGURATION - its
//! lexer only takes the pragma at the top level, measured), so the text is
//! spliced in as its own lines and [`remap_diagnostics`] turns the
//! compiler's `project.st:N:` back into `globals.gvl:M:` for those lines.
//!
//! # Public API
//!
//! - `pub const GLOBALS_FILE_NAME: &str = "globals.gvl"`
//! - `pub fn parse_globals(text: &str, file_name: &str) -> Result<Vec<Global>, SpecError>`
//!   (`Global` is project_io's: what splice_external_blocks takes)
//! - `pub fn check_names(globals: &[Global], io_globals: &[Global]) -> Result<(), SpecError>`
//! - `pub fn splice_globals(source_text: &str, globals_text: &str) -> Result<(String, usize, usize), SpecError>`
//! - `pub fn remap_diagnostics(diag: &str, source_name: &str, first: usize, count: usize, globals_name: &str) -> String`
//!   (the Python's default `globals_name` is [`GLOBALS_FILE_NAME`])

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use regex::{Captures, Regex};
use wasmplc_modkit::python_text::str_repr;

use crate::project_io::{
    declaration_colon, is_python_space, mask_st, python_split, python_strip, Global, SpecError,
    CONFIGURATION_RE, IDENT_RE,
};

pub const GLOBALS_FILE_NAME: &str = "globals.gvl";

static BLOCK_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?is)\bVAR_GLOBAL\b((?:\s+(?:CONSTANT|RETAIN|NON_RETAIN|PERSISTENT)\b)*)(.*?)\bEND_VAR\b",
    )
    .expect("BLOCK_RE")
});
static AT_WORD_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\bAT\b").expect("AT_WORD_RE"));
static SIZED_STRING_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^W?STRING\s*[\[(]").expect("SIZED_STRING_RE"));
static ARRAY_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^ARRAY\b").expect("ARRAY_RE"));

fn line_of(text: &str, offset: usize) -> usize {
    text.as_bytes()[..offset]
        .iter()
        .filter(|&&b| b == b'\n')
        .count()
        + 1
}

/// The offset of the first character that is not space, if any.
fn first_non_space(text: &str) -> Option<usize> {
    text.char_indices()
        .find(|&(_, c)| !is_python_space(c))
        .map(|(i, _)| i)
}

/// Every global the file declares, in order: one per name, so `a, b :
/// INT;` is two, with its block's `constant` and `retain` and the file's
/// `line`. `type_text` is the source text verbatim (an `ARRAY[0..9] OF
/// INT` stays one), which is what the injected VAR_EXTERNAL repeats.
/// SpecError naming the file's line.
pub fn parse_globals(text: &str, file_name: &str) -> Result<Vec<Global>, SpecError> {
    // Offsets into `masked` are offsets into `text` (mask_st keeps bytes).
    let masked = mask_st(text);
    let fail = |offset: usize, msg: &str| -> SpecError {
        SpecError::new(format!("{file_name}:{}: {msg}", line_of(text, offset)))
    };
    let only_blocks = "only VAR_GLOBAL ... END_VAR blocks belong in this file";

    let mut out = Vec::new();
    let mut pos = 0;
    for block in BLOCK_RE.captures_iter(&masked) {
        let whole = block.get(0).expect("group 0");
        if let Some(stray) = first_non_space(&masked[pos..whole.start()]) {
            return Err(fail(pos + stray, only_blocks));
        }
        pos = whole.end();

        let qualifiers_text = block[1].to_uppercase();
        let qualifiers = python_split(&qualifiers_text);
        for q in &qualifiers {
            if *q == "NON_RETAIN" || *q == "PERSISTENT" {
                return Err(fail(
                    whole.start(),
                    &format!(
                        "VAR_GLOBAL {q} is not supported - use VAR_GLOBAL or VAR_GLOBAL RETAIN"
                    ),
                ));
            }
        }
        let constant = qualifiers.contains(&"CONSTANT");
        let retain = qualifiers.contains(&"RETAIN");
        if constant && retain {
            return Err(fail(
                whole.start(),
                "a global cannot be both CONSTANT and RETAIN",
            ));
        }

        let body = block.get(2).expect("group 2");
        let mut decl_start = body.start();
        for piece in body.as_str().split(';') {
            let decl_end = decl_start + piece.len();
            if let Some(indent) = first_non_space(piece) {
                let at = decl_start + indent;
                let Some(colon) = declaration_colon(piece) else {
                    return Err(fail(
                        at,
                        &format!(
                            "not a declaration: {}",
                            str_repr(python_strip(&text[at..decl_end]))
                        ),
                    ));
                };
                let left = &piece[..colon];
                if AT_WORD_RE.is_match(left) {
                    return Err(fail(
                        at,
                        "an address belongs in the I/O map, not in globals.gvl - \
                         map the channel and use its tag",
                    ));
                }
                let type_end = piece[colon + 1..]
                    .find(":=")
                    .map_or(piece.len(), |assign| colon + 1 + assign);
                let type_text = python_split(&piece[colon + 1..type_end]).join(" ");
                if type_text.is_empty() {
                    return Err(fail(at, "a declaration needs a type"));
                }
                // Two type forms matiec cannot take here (measured, iec2c
                // 2026-10-03). A sized string is not a type matiec ever
                // finished: its type checker leaves `STRING[n]` without one
                // (`datatype=NULL`), so the C generator dies on it - an
                // internal error as a global, a segfault as a program's
                // local - and its VAR_EXTERNAL rule has no place for one
                // anyway. An unnamed array is a different type on each side
                // ("Data type mismatch between external and global
                // variable").
                if SIZED_STRING_RE.is_match(&type_text) {
                    return Err(fail(
                        at,
                        "the compiler cannot handle a string with a length - \
                         use STRING (up to 126 characters)",
                    ));
                }
                if ARRAY_RE.is_match(&type_text) {
                    return Err(fail(
                        at,
                        "a global array needs a named type: declare \
                         `TYPE Buffer : ARRAY[0..9] OF INT; END_TYPE` in an .st file \
                         and write `buf : Buffer;` here",
                    ));
                }
                for raw in left.split(',') {
                    let name = python_strip(raw);
                    if !IDENT_RE.is_match(name) {
                        return Err(fail(
                            at,
                            &format!("{} is not a variable name", str_repr(name)),
                        ));
                    }
                    out.push(Global {
                        name: name.to_owned(),
                        type_text: type_text.clone(),
                        constant,
                        retain: Some(retain),
                        line: Some(line_of(text, at)),
                        what: "global variable".into(),
                        file: file_name.to_owned(),
                    });
                }
            }
            decl_start = decl_end + 1;
        }
    }
    if let Some(stray) = first_non_space(&masked[pos..]) {
        return Err(fail(pos + stray, only_blocks));
    }
    Ok(out)
}

/// A global's name is the whole of its identity in user code, so two
/// declarations of one name - in the file, or the file and the I/O map -
/// are refused here, with the file's line, rather than as the compiler's
/// duplicate-declaration error on a line of the generated source.
pub fn check_names(globals: &[Global], io_globals: &[Global]) -> Result<(), SpecError> {
    let io_names: HashSet<String> = io_globals.iter().map(|g| g.name.to_lowercase()).collect();
    let mut seen: HashMap<String, usize> = HashMap::new();
    for g in globals {
        let key = g.name.to_lowercase();
        let line = g.line.unwrap_or(0);
        if io_names.contains(&key) {
            return Err(SpecError::new(format!(
                "{}:{line}: {} is already an I/O tag in io_map.json - give the global another name",
                g.file,
                str_repr(&g.name)
            )));
        }
        if let Some(first) = seen.get(&key) {
            return Err(SpecError::new(format!(
                "{}:{line}: {} is already declared on line {first}",
                g.file,
                str_repr(&g.name)
            )));
        }
        seen.insert(key, line);
    }
    Ok(())
}

/// Puts the file's text into the CONFIGURATION, on the lines right after
/// the `CONFIGURATION <name>` line (before any RESOURCE - where IEC puts
/// configuration globals). Returns (source, first, count): the 1-based
/// line the file's first line landed on and how many lines it took, for
/// [`remap_diagnostics`].
///
/// Its own lines, unlike the I/O block that rides the CONFIGURATION line:
/// this text is the user's, and an error in it has to be reported on its
/// own line of its own file - which a one-line splice would make
/// impossible. A generated CONFIGURATION comes after every POU, so in the
/// normal case nothing the user wrote moves at all; remap_diagnostics
/// shifts back whatever does.
pub fn splice_globals(
    source_text: &str,
    globals_text: &str,
) -> Result<(String, usize, usize), SpecError> {
    let Some(m) = CONFIGURATION_RE.captures(source_text) else {
        return Err(SpecError::new(format!(
            "{GLOBALS_FILE_NAME} declares globals but no `CONFIGURATION <name>` line was found \
             in the project source to put them in"
        )));
    };
    let line_end = m.get(1).map_or(0, |g| g.end());
    // A block with nothing in it - the table's state after its last row
    // was deleted - is legal here and refused by matiec ("invalid global
    // variable(s) declaration"), so it goes as blanks: same newlines, so
    // every line still lands where remap_diagnostics says. One space a
    // character, as the Python wrote it; blocks are blanked last first, so
    // the offsets of those before stay right.
    let masked = mask_st(globals_text);
    let mut globals_text = globals_text.to_owned();
    let empty_blocks: Vec<(usize, usize)> = BLOCK_RE
        .captures_iter(&masked)
        .filter(|block| first_non_space(&block[2]).is_none())
        .map(|block| {
            let whole = block.get(0).expect("group 0");
            (whole.start(), whole.end())
        })
        .collect();
    for (start, end) in empty_blocks.into_iter().rev() {
        let blank: String = globals_text[start..end]
            .chars()
            .map(|c| if c == '\n' { '\n' } else { ' ' })
            .collect();
        globals_text.replace_range(start..end, &blank);
    }
    let mut source = source_text.to_owned();
    let eol = match source[line_end..].find('\n') {
        Some(i) => line_end + i,
        None => {
            source.push('\n');
            source.len() - 1
        }
    };
    if !globals_text.ends_with('\n') {
        globals_text.push('\n');
    }
    let first = line_of(&source, eol) + 1;
    let count = globals_text.matches('\n').count();
    source.insert_str(eol + 1, &globals_text);
    Ok((source, first, count))
}

/// The compiler's locations in `<source_name>` - `:N:`, or the
/// `:N-C..M-D:` span matiec's type checker prints - with the spliced
/// file's lines (first .. first+count-1) said as `<globals_name>` and its
/// own line numbers, and every line after them moved back up by `count`;
/// so each error names the file and line somebody can open.
pub fn remap_diagnostics(
    diag: &str,
    source_name: &str,
    first: usize,
    count: usize,
    globals_name: &str,
) -> String {
    let Ok(pattern) = Regex::new(&format!(
        r"{}:([0-9]+)((?:-[0-9]+)?)(?:\.\.([0-9]+)((?:-[0-9]+)?))?:",
        regex::escape(source_name)
    )) else {
        return diag.to_owned();
    };
    let (first, count) = (first as i128, count as i128);
    let fix = |m: &Captures| -> String {
        let Ok(n) = m[1].parse::<i128>() else {
            return m[0].to_owned();
        };
        if n < first {
            return m[0].to_owned();
        }
        let inside = n < first + count;
        let name = if inside { globals_name } else { source_name };
        let line = |k: i128| if inside { k - first + 1 } else { k - count };
        let mut out = format!("{name}:{}{}", line(n), &m[2]);
        if let Some(end_line) = m.get(3) {
            let Ok(end_line) = end_line.as_str().parse::<i128>() else {
                return m[0].to_owned();
            };
            out += &format!("..{}{}", line(end_line), &m[4]);
        }
        out + ":"
    };
    pattern.replace_all(diag, fix).into_owned()
}
