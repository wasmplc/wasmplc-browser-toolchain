//! loop_check - refuse a loop whose end is not statically known
//! (../loop_check.py, function for function).
//!
//! The scan watchdog catches a program that never returns by ending the
//! process (wasmplc-runtime-linux/spec/scan-engine-protocol.md §3a), and
//! the tolerated-overrun fault catches one that is merely late. Both are
//! DETECTION. This is the tier above them, the one safety-certified
//! practice relies on (IEC 61508-3, ISO 13849, PLCopen's guidelines,
//! CODESYS's Static Analysis add-on): an unbounded loop is refused at build
//! time, so a hung device becomes a build error instead of a restart.
//!
//! WHAT THIS IS NOT: it is SYNTACTIC, not a proof. `FOR i := 1 TO n` with
//! a runtime `n` terminates but may take an hour; `WHILE x < limit` may be
//! perfectly bounded by arithmetic no checker will follow. Halting is
//! undecidable, so what this buys is that the OBVIOUS cases stop being
//! deployable - and the watchdog remains the enforcement of record.
//!
//! WHY ST NEEDS NO RECURSION CHECK: matiec makes recursion impossible,
//! verified rather than assumed (2026-08-15): a function calling itself is
//! rejected because inside a FUNCTION the name is the return variable, and
//! mutual recursion requires a forward reference, which matiec's
//! single-pass declaration-before-use refuses. Python is the language where
//! recursion is both possible and dangerous - MicroPython's stack is small
//! - so it is checked there.
//!
//! THE TIERS ARE THE DETERMINISM CLASSES (spec/languages.md §2): hard-RT
//! languages (ST, IL, and the ST generated from diagrams) run under a
//! period they must meet: an unbounded loop is REFUSED. Python is a soft
//! task with a budget check and a recoverable fault path, so it WARNS. A
//! project may opt out entirely with `"strict_loops": false` in
//! wasmplc.json, which is a session-attributed decision, not a default.
//!
//! The Python read a Python task with `ast.parse`; this reads it with
//! Ruff's parser set to Python 3.12's grammar (the oracle's), and walks
//! the tree as `ast.walk` did. The server's server/src/loop_check.rs is
//! the ST/IL half of this, which the ST/IL code here is taken from.
//!
//! Public API:
//! - [`LoopKind`] (`'while' | 'repeat' | 'jump' | 'recursion'`, with
//!   [`LoopKind::as_str`]).
//! - [`LoopFinding`] `{file, line, kind, excerpt}` with
//!   [`LoopFinding::message`].
//! - [`check_il`]`(text, filename) -> Vec<LoopFinding>`,
//!   [`check_st`]`(text, filename) -> Vec<LoopFinding>`,
//!   [`check_python`]`(text, filename) -> Vec<LoopFinding>`.
//! - [`check_files`]`(&BTreeMap<String, String>) -> (refused, warned)`.
//! - [`format_report`]`(&[LoopFinding], refusing: bool) -> String`.
//! - [`python_splitlines`]`(&str) -> Vec<String>`: Python's
//!   `str.splitlines()`, which other modules' line numbers rest on too;
//!   [`python_digit_value`]`(char) -> Option<u32>`: a decimal digit of any
//!   script, as Python's `int()` reads it.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::LazyLock;

use regex::Regex;

use ruff_python_ast::token::TokenKind;
use ruff_python_ast::visitor::source_order::{walk_expr, walk_stmt, SourceOrderVisitor};
use ruff_python_ast::{ExceptHandler, Expr, Mod, PythonVersion, Stmt, StmtFunctionDef};
use ruff_python_parser::{parse_unchecked, Mode, ParseOptions};
use ruff_text_size::{Ranged, TextSize};

/// What kind of loop a finding is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoopKind {
    While,
    Repeat,
    Jump,
    Recursion,
}

impl LoopKind {
    /// The Python's name for it.
    pub fn as_str(self) -> &'static str {
        match self {
            LoopKind::While => "while",
            LoopKind::Repeat => "repeat",
            LoopKind::Jump => "jump",
            LoopKind::Recursion => "recursion",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoopFinding {
    pub file: String,
    pub line: usize,
    pub kind: LoopKind,
    pub excerpt: String,
}

impl LoopFinding {
    pub fn new(file: &str, line: usize, kind: LoopKind, excerpt: String) -> Self {
        LoopFinding {
            file: file.to_owned(),
            line,
            kind,
            excerpt,
        }
    }

    pub fn message(&self) -> String {
        let what = match self.kind {
            LoopKind::While => "a WHILE loop whose end is not statically known",
            LoopKind::Repeat => "a REPEAT loop whose end is not statically known",
            LoopKind::Jump => "a backward JMP, which is a loop whose end is not statically known",
            LoopKind::Recursion => "recursion",
        };
        let fix = match self.kind {
            LoopKind::Recursion => {
                "Rewrite it as a loop - MicroPython's stack is small and a deep call chain \
                 faults the task"
            }
            _ => "Bound it with FOR, or assert the bound: (* wasmplc:bounded 500 *)",
        };
        format!(
            "{}:{}  {}\n  A real-time task may not contain {what}: a scan that never returns is\n  \
             caught by the watchdog, which ends the process and restarts it.\n  {fix}",
            self.file, self.line, self.excerpt
        )
    }
}

// -- text as Python reads it ------------------------------------------------

/// What Python counts as space (`str.isspace`, `\s`): Unicode's, and the
/// four ASCII separators (file, group, record, unit) with it.
fn is_python_space(character: char) -> bool {
    character.is_whitespace() || matches!(character, '\x1c'..='\x1f')
}

/// Where Python's `str.splitlines` ends a line.
fn ends_a_line(character: char) -> bool {
    matches!(
        character,
        '\n' | '\r'
            | '\u{0b}'
            | '\u{0c}'
            | '\u{1c}'
            | '\u{1d}'
            | '\u{1e}'
            | '\u{85}'
            | '\u{2028}'
            | '\u{2029}'
    )
}

/// The lines of a text as Python's `str.splitlines` gives them: `\r\n` is
/// one end, and a text that ends in one has no empty line after it.
fn lines_of(text: &[char]) -> Vec<&[char]> {
    let mut lines = Vec::new();
    let (mut start, mut at) = (0, 0);
    while at < text.len() {
        if ends_a_line(text[at]) {
            lines.push(&text[start..at]);
            if text[at] == '\r' && text.get(at + 1) == Some(&'\n') {
                at += 1;
            }
            start = at + 1;
        }
        at += 1;
    }
    if start < text.len() {
        lines.push(&text[start..]);
    }
    lines
}

/// Python's `text.splitlines()`.
pub fn python_splitlines(text: &str) -> Vec<String> {
    let text: Vec<char> = text.chars().collect();
    lines_of(&text)
        .into_iter()
        .map(|line| line.iter().collect())
        .collect()
}

static DECIMAL_DIGIT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\d$").expect("a valid pattern"));

/// The value of one decimal digit of any script, as Python's `int()` and
/// `\d` read it (`'\u0664'` is 4): Unicode's decimal digits come in runs
/// of ten from a zero, so a digit is how far it is from the start of its
/// run, modulo ten. None for what is no decimal digit.
pub fn python_digit_value(digit: char) -> Option<u32> {
    let is_digit = |c: char| DECIMAL_DIGIT.is_match(c.encode_utf8(&mut [0; 4]));
    if !is_digit(digit) {
        return None;
    }
    let mut start = digit as u32;
    while let Some(before) = start.checked_sub(1).and_then(char::from_u32) {
        if !is_digit(before) {
            break;
        }
        start -= 1;
    }
    Some((digit as u32 - start) % 10)
}

fn starts_with(text: &[char], at: usize, what: &str) -> bool {
    what.chars()
        .enumerate()
        .all(|(offset, character)| text.get(at + offset) == Some(&character))
}

fn find(text: &[char], from: usize, what: &str) -> Option<usize> {
    (from..text.len()).find(|&at| starts_with(text, at, what))
}

/// A character of a word as Python's `\w` has it (`str.isalnum()` or `_`).
fn is_of_a_word(character: char) -> bool {
    character.is_alphanumeric() || character == '_'
}

/// One letter in either case, as Python's `re.IGNORECASE` compares: the
/// dotless and the dotted I of Turkish are an `i` to it, the long s an
/// `s`, and the Kelvin sign a `k`.
fn folded(character: char) -> char {
    match character {
        '\u{131}' | '\u{130}' => 'i',
        '\u{17f}' => 's',
        '\u{212a}' => 'k',
        other => other.to_ascii_lowercase(),
    }
}

/// `[A-Za-z_]` under `re.IGNORECASE`: the four non-ASCII letters that fold
/// to an ASCII one are in it too.
fn is_name_start_ignoring_case(character: char) -> bool {
    character.is_ascii_alphabetic()
        || character == '_'
        || matches!(character, '\u{130}' | '\u{131}' | '\u{17f}' | '\u{212a}')
}

fn is_name_char_ignoring_case(character: char) -> bool {
    is_name_start_ignoring_case(character) || character.is_ascii_digit()
}

/// Whether `word` (in lower case) is at `at`, in either case, a word of
/// its own on both sides (`\bWORD\b` under `re.IGNORECASE`).
fn word_at(line: &[char], at: usize, word: &str) -> bool {
    let length = word.chars().count();
    word.chars()
        .enumerate()
        .all(|(offset, letter)| line.get(at + offset).is_some_and(|c| folded(*c) == letter))
        && (at == 0 || !is_of_a_word(line[at - 1]))
        && line.get(at + length).is_none_or(|c| !is_of_a_word(*c))
}

// -- ST ---------------------------------------------------------------------

/// Comments and string literals, replaced by spaces so every line and
/// column still lines up. A WHILE inside a comment is not a loop, and a
/// checker that cannot tell is worse than none - it teaches people to
/// disable it.
fn blank_st_noise(text: &[char]) -> Vec<char> {
    let mut out = text.to_vec();
    let length = text.len();
    let mut at = 0;
    while at < length {
        if starts_with(text, at, "(*") {
            let end = find(text, at + 2, "*)").map_or(length, |found| found + 2);
            for character in &mut out[at..end] {
                if *character != '\n' {
                    *character = ' ';
                }
            }
            at = end;
        } else if starts_with(text, at, "//") {
            let end = find(text, at, "\n").unwrap_or(length);
            out[at..end].fill(' ');
            at = end;
        } else if text[at] == '\'' || text[at] == '"' {
            let quote = text[at];
            let mut end = at + 1;
            while end < length && text[end] != quote {
                // `$` is IEC's escape: what follows it is not the end.
                end += if text[end] == '$' { 2 } else { 1 };
            }
            let end = (end + 1).min(length);
            for character in &mut out[at..end] {
                if *character != '\n' {
                    *character = ' ';
                }
            }
            at = end;
        } else {
            at += 1;
        }
    }
    out
}

/// `(* wasmplc:bounded 500 *)` in ST, `# wasmplc:bounded 500` in Python, on
/// the loop's own line or the line above it: `wasmplc:\s*bounded`, in
/// either case. The number is documentation - nothing verifies it - but
/// writing one is a deliberate act, and the build records which loops were
/// asserted rather than proved.
fn says_bounded(line: &[char]) -> bool {
    (0..line.len()).any(|at| {
        let Some(after_colon) = "wasmplc:"
            .chars()
            .enumerate()
            .all(|(offset, letter)| line.get(at + offset).is_some_and(|c| folded(*c) == letter))
            .then_some(at + "wasmplc:".len())
        else {
            return false;
        };
        let word = (after_colon..line.len())
            .find(|&next| !is_python_space(line[next]))
            .unwrap_or(line.len());
        "bounded".chars().enumerate().all(|(offset, letter)| {
            line.get(word + offset)
                .is_some_and(|c| folded(*c) == letter)
        })
    })
}

/// The pragma may sit on the loop's line or the one above - both read
/// naturally, and requiring one placement is the kind of rule people get
/// wrong once and then distrust.
fn bounded_nearby(raw_lines: &[&[char]], index: usize) -> bool {
    let says = |index: usize| raw_lines.get(index).is_some_and(|line| says_bounded(line));
    says(index) || (index > 0 && says(index - 1))
}

fn excerpt(raw_lines: &[&[char]], index: usize) -> String {
    raw_lines
        .get(index)
        .map(|line| {
            line.iter()
                .collect::<String>()
                .trim_matches(is_python_space)
                .to_owned()
        })
        .unwrap_or_default()
}

/// The label a line of IL starts with: `^\s*([A-Za-z_][A-Za-z0-9_]*)\s*:`
/// with no `=` after the colon (`x := 1` is no label).
fn label_of(line: &[char]) -> Option<String> {
    let start = line.iter().position(|c| !is_python_space(*c))?;
    if !(line[start].is_ascii_alphabetic() || line[start] == '_') {
        return None;
    }
    let end = (start..line.len())
        .find(|&at| !(line[at].is_ascii_alphanumeric() || line[at] == '_'))
        .unwrap_or(line.len());
    let colon = (end..line.len()).find(|&at| !is_python_space(line[at]))?;
    (line[colon] == ':' && line.get(colon + 1) != Some(&'='))
        .then(|| line[start..end].iter().collect::<String>().to_uppercase())
}

/// The labels a line of IL jumps to: `\bJMPC?N?\b\s+([A-Za-z_][A-Za-z0-9_]*)`
/// under `re.IGNORECASE`, each match where the last one ended.
fn jumps_of(line: &[char]) -> Vec<String> {
    let mut targets = Vec::new();
    let mut at = 0;
    while at < line.len() {
        let after = ["jmpcn", "jmpc", "jmpn", "jmp"]
            .into_iter()
            .find(|word| word_at(line, at, word))
            .map(|word| at + word.len());
        let Some(after) = after else {
            at += 1;
            continue;
        };
        let name = (after..line.len())
            .find(|&next| !is_python_space(line[next]))
            .unwrap_or(line.len());
        if name == after
            || !line
                .get(name)
                .is_some_and(|c| is_name_start_ignoring_case(*c))
        {
            at += 1;
            continue;
        }
        let end = (name..line.len())
            .find(|&next| !is_name_char_ignoring_case(line[next]))
            .unwrap_or(line.len());
        targets.push(line[name..end].iter().collect::<String>().to_uppercase());
        at = end;
    }
    targets
}

/// A backward JMP in IL - the same construct WHILE is in ST, written the
/// way IL writes it. A label defined at or before the jump's own line
/// means the jump can return to it, which is a loop.
///
/// IL has no loop keyword: it loops by jumping BACKWARDS to a label. A
/// keyword scan alone would leave every .il file unchecked while appearing
/// to cover it.
pub fn check_il(text: &str, filename: &str) -> Vec<LoopFinding> {
    let text: Vec<char> = text.chars().collect();
    let raw_lines = lines_of(&text);
    let plain = blank_st_noise(&text);
    let lines = lines_of(&plain);
    let mut labels: HashMap<String, usize> = HashMap::new();
    for (index, line) in lines.iter().enumerate() {
        if let Some(label) = label_of(line) {
            labels.entry(label).or_insert(index);
        }
    }
    let mut findings = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        for target in jumps_of(line) {
            // A forward jump: control moves on, it does not loop.
            if labels.get(&target).is_none_or(|&at| at > index) {
                continue;
            }
            if bounded_nearby(&raw_lines, index) {
                continue;
            }
            findings.push(LoopFinding::new(
                filename,
                index + 1,
                LoopKind::Jump,
                excerpt(&raw_lines, index),
            ));
        }
    }
    findings
}

/// WHILE and REPEAT. FOR is not reported: IEC evaluates its limit once at
/// entry, so it terminates - it may still be slow, which is the budget
/// check's and the watchdog's business, not this one's.
pub fn check_st(text: &str, filename: &str) -> Vec<LoopFinding> {
    let text: Vec<char> = text.chars().collect();
    let raw_lines = lines_of(&text);
    let plain = blank_st_noise(&text);
    let mut findings = Vec::new();
    for (index, line) in lines_of(&plain).into_iter().enumerate() {
        // The first of the two on a line is the one named. REPEAT's own
        // UNTIL closes it; only the opening keyword counts.
        let first = (0..line.len()).find_map(|at| {
            if word_at(line, at, "while") {
                Some(LoopKind::While)
            } else if word_at(line, at, "repeat") {
                Some(LoopKind::Repeat)
            } else {
                None
            }
        });
        let Some(kind) = first else { continue };
        if bounded_nearby(&raw_lines, index) {
            continue;
        }
        findings.push(LoopFinding::new(
            filename,
            index + 1,
            kind,
            excerpt(&raw_lines, index),
        ));
    }
    findings
}

// -- Python -----------------------------------------------------------------

/// Line numbers as CPython's tokenizer counts them: it reads `\r\n` and a
/// lone `\r` as `\n` before anything else, and nothing else ends a line
/// (a form feed does not).
struct LineStarts(Vec<usize>);

impl LineStarts {
    fn of(text: &str) -> Self {
        let bytes = text.as_bytes();
        let mut starts = vec![0];
        let mut at = 0;
        while at < bytes.len() {
            match bytes[at] {
                b'\n' => starts.push(at + 1),
                b'\r' if bytes.get(at + 1) == Some(&b'\n') => {
                    starts.push(at + 2);
                    at += 1;
                }
                b'\r' => starts.push(at + 1),
                _ => {}
            }
            at += 1;
        }
        LineStarts(starts)
    }

    /// The 1-based line of a byte offset.
    fn line_of(&self, offset: TextSize) -> usize {
        let offset = offset.to_usize();
        self.0.partition_point(|&start| start <= offset)
    }
}

/// One `def` (not `async def`: that is another node to `ast`) and where
/// `ast.walk` meets it: how deep in CPython's tree, and where in the text.
struct FunctionSeen<'a> {
    def: &'a StmtFunctionDef,
    /// The same def as a statement, to walk.
    statement: &'a Stmt,
    depth: usize,
}

/// Every `while` and every plain `def` of a module, each `def` with the
/// depth CPython's tree has it at - which is where `ast.walk`, breadth
/// first, meets it. Ruff's tree is flatter than CPython's in two places,
/// both counted here as CPython counts them: an `elif` is an If inside the
/// one before it, and an `except` or a `case` is a node of its own between
/// the statement and its body.
#[derive(Default)]
struct StatementsSeen<'a> {
    whiles: Vec<TextSize>,
    functions: Vec<FunctionSeen<'a>>,
}

impl<'a> StatementsSeen<'a> {
    fn body(&mut self, body: &'a [Stmt], depth: usize) {
        for statement in body {
            self.statement(statement, depth);
        }
    }

    fn statement(&mut self, statement: &'a Stmt, depth: usize) {
        match statement {
            Stmt::FunctionDef(def) => {
                if !def.is_async {
                    self.functions.push(FunctionSeen {
                        def,
                        statement,
                        depth,
                    });
                }
                self.body(&def.body, depth + 1);
            }
            Stmt::ClassDef(class) => self.body(&class.body, depth + 1),
            Stmt::While(while_statement) => {
                self.whiles.push(while_statement.range().start());
                self.body(&while_statement.body, depth + 1);
                self.body(&while_statement.orelse, depth + 1);
            }
            Stmt::For(for_statement) => {
                self.body(&for_statement.body, depth + 1);
                self.body(&for_statement.orelse, depth + 1);
            }
            Stmt::If(if_statement) => {
                self.body(&if_statement.body, depth + 1);
                // `elif` number n is an If n levels down; the `else` after
                // n of them is the body of the last.
                let mut clause_depth = depth;
                for clause in &if_statement.elif_else_clauses {
                    if clause.test.is_some() {
                        clause_depth += 1;
                    }
                    self.body(&clause.body, clause_depth + 1);
                }
            }
            Stmt::With(with_statement) => self.body(&with_statement.body, depth + 1),
            Stmt::Try(try_statement) => {
                self.body(&try_statement.body, depth + 1);
                for handler in &try_statement.handlers {
                    let ExceptHandler::ExceptHandler(handler) = handler;
                    self.body(&handler.body, depth + 2);
                }
                self.body(&try_statement.orelse, depth + 1);
                self.body(&try_statement.finalbody, depth + 1);
            }
            Stmt::Match(match_statement) => {
                for case in &match_statement.cases {
                    self.body(&case.body, depth + 2);
                }
            }
            _ => {}
        }
    }
}

/// The names called directly (`name(...)`) anywhere inside a node - its
/// decorators, defaults and annotations included, as `ast.walk` of the
/// node includes them.
#[derive(Default)]
struct CallsSeen<'a> {
    names: Vec<&'a str>,
}

impl<'a> SourceOrderVisitor<'a> for CallsSeen<'a> {
    fn visit_expr(&mut self, expr: &'a Expr) {
        if let Expr::Call(call) = expr {
            if let Expr::Name(name) = call.func.as_ref() {
                self.names.push(name.id.as_str());
            }
        }
        walk_expr(self, expr);
    }
}

/// `while` loops and recursion, from the real syntax tree - no guessing,
/// since Python hands one over.
///
/// `for` is not reported: it iterates something finite. A generator that
/// never ends would defeat that, and is out of scope rather than silently
/// covered.
pub fn check_python(text: &str, filename: &str) -> Vec<LoopFinding> {
    // Two things CPython refuses that Ruff reads: a byte-order mark where
    // code is ("invalid non-printable character U+FEFF"), the first
    // character too, which Ruff skips; and a NUL anywhere, in a string or a
    // comment too ("source code string cannot contain null bytes").
    if text.starts_with('\u{feff}') || text.contains('\0') {
        return Vec::new();
    }
    let options = ParseOptions::from(Mode::Module).with_target_version(PythonVersion::PY312);
    let parsed = parse_unchecked(text, options);
    if parsed.has_syntax_errors() {
        return Vec::new(); // the compiler will say it better than this can
    }
    let Mod::Module(module) = parsed.syntax() else {
        return Vec::new();
    };
    let raw_text: Vec<char> = text.chars().collect();
    let raw_lines = lines_of(&raw_text);
    let line_starts = LineStarts::of(text);

    let mut seen = StatementsSeen::default();
    seen.body(&module.body, 1);

    let mut findings: Vec<LoopFinding> = seen
        .whiles
        .iter()
        .map(|&start| line_starts.line_of(start))
        .filter(|&line| !bounded_nearby(&raw_lines, line - 1))
        .map(|line| {
            LoopFinding::new(
                filename,
                line,
                LoopKind::While,
                excerpt(&raw_lines, line - 1),
            )
        })
        .collect();
    findings.extend(recursive_functions(
        &seen.functions,
        parsed.tokens(),
        &line_starts,
        filename,
    ));
    findings.sort_by_key(|finding| finding.line);
    findings
}

/// Any cycle in the module's own call graph. Names only - a call through a
/// variable or an attribute is not followed, so this catches the shape
/// people write and not every shape possible.
fn recursive_functions(
    functions: &[FunctionSeen],
    tokens: &ruff_python_ast::token::Tokens,
    line_starts: &LineStarts,
    filename: &str,
) -> Vec<LoopFinding> {
    // `{n.name: n for n in ast.walk(tree)}`: of two defs of one name, the
    // one `ast.walk` meets last - the deeper, or of the same depth the
    // later in the text.
    let mut defs: BTreeMap<&str, &FunctionSeen> = BTreeMap::new();
    for function in functions {
        let name = function.def.name.as_str();
        let is_met_later = defs.get(name).is_none_or(|known| {
            (function.depth, function.def.range().start())
                > (known.depth, known.def.range().start())
        });
        if is_met_later {
            defs.insert(name, function);
        }
    }
    let calls: HashMap<&str, HashSet<&str>> = defs
        .iter()
        .map(|(name, function)| {
            let mut seen = CallsSeen::default();
            walk_stmt(&mut seen, function.statement);
            let called: HashSet<&str> = seen
                .names
                .iter()
                .filter_map(|called| defs.get_key_value(called).map(|(name, _)| *name))
                .collect();
            (*name, called)
        })
        .collect();

    let mut in_cycle: BTreeSet<&str> = BTreeSet::new();
    for &start in defs.keys() {
        let mut seen_names: HashSet<&str> = HashSet::new();
        let mut stack = vec![start];
        'search: while let Some(current) = stack.pop() {
            for &next in calls.get(current).into_iter().flatten() {
                if next == start {
                    in_cycle.insert(start);
                    break 'search;
                }
                if seen_names.insert(next) {
                    stack.push(next);
                }
            }
        }
    }

    in_cycle
        .into_iter()
        .map(|name| {
            LoopFinding::new(
                filename,
                def_line(defs[name].def, tokens, line_starts),
                LoopKind::Recursion,
                format!("def {name}(...)"),
            )
        })
        .collect()
}

/// The line of a def's `def` keyword, which is CPython's `lineno` for it:
/// Ruff's range of a def begins at its first decorator.
fn def_line(
    def: &StmtFunctionDef,
    tokens: &ruff_python_ast::token::Tokens,
    line_starts: &LineStarts,
) -> usize {
    let after_decorators = def
        .decorator_list
        .last()
        .map_or(def.range().start(), |decorator| decorator.range().end());
    let keyword = tokens
        .iter()
        .find(|token| {
            token.kind() == TokenKind::Def
                && token.start() >= after_decorators
                && token.start() < def.name.range().start()
        })
        .map_or(def.name.range().start(), |token| token.start());
    line_starts.line_of(keyword)
}

// -- the verdict ------------------------------------------------------------

/// (refused, warned) over a project's sources, keyed by file name.
///
/// The split is the determinism class: a hard-RT language runs under a
/// period it must meet, while a Python task has a budget check and a
/// recoverable fault path - so the same loop is a refusal in one and a
/// warning in the other.
pub fn check_files(files: &BTreeMap<String, String>) -> (Vec<LoopFinding>, Vec<LoopFinding>) {
    let mut refused = Vec::new();
    let mut warned = Vec::new();
    for (name, text) in files {
        let lower = name.to_lowercase();
        if lower.ends_with(".il") {
            // IL carries both: ST-shaped keywords are legal in matiec's
            // dialect, and IL's own backward JMP.
            refused.extend(check_st(text, name));
            refused.extend(check_il(text, name));
        } else if lower.ends_with(".st") {
            refused.extend(check_st(text, name));
        } else if lower.ends_with(".py") {
            warned.extend(check_python(text, name));
        }
    }
    (refused, warned)
}

pub fn format_report(findings: &[LoopFinding], refusing: bool) -> String {
    let head = if refusing {
        format!(
            "{} unbounded loop(s) - a real-time task may not contain one:",
            findings.len()
        )
    } else {
        format!(
            "{} unbounded loop(s) or recursion in Python task(s):",
            findings.len()
        )
    };
    let mut said = vec![head];
    said.extend(findings.iter().map(LoopFinding::message));
    said.join("\n")
}
