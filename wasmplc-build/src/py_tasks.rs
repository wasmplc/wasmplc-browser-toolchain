//! py_tasks - the Python (MicroPython) task front-end (../py_tasks.py,
//! function for function).
//!
//! A Python task is an ordinary task in the project's structured config
//! (spec/task-config.md) whose instance `pou` names a `.py` file instead of
//! an ST PROGRAM. The build freezes the file to bytecode with mpy-cross,
//! generates py_bridge.c (VM init, per-task scan bodies entered through
//! wasmplc_drive, wasmplc-toolchain/wasmplc-build/mpy/eh/setjmp.h - the
//! watchdog/attribution markers, fault-to-trap), and a
//! generated `io` binding over the packed process image - then everything
//! compiles into the SAME wasm module as the IEC tasks, which
//! wasmplc-server/benchmarks/python_mixed/ measured costs the hard-RT path
//! nothing.
//!
//! Dispatch uses the IEC compiler's own time base: the glue's tick loop
//! fires a Python task on `tick % divisor == 0`, exactly the gate the
//! compiler generates for its own tasks, so `wasmplc.tasks` metadata,
//! `task_run` profiling and plctest's tick arithmetic hold for Python tasks
//! with no special cases. The tasks are DECLARED to the compiler as
//! programless TASKs (partition keeps them in the model), so the common
//! tick is the GCD of every interval, Python included - Python may be the
//! fastest task, or the only one (a Python-only project carries the
//! generated idle PROGRAM, [`idle_pou_text`], because matiec's grammar
//! wants one PROGRAM per RESOURCE).
//!
//! A `.py` file with NO top-level `scan()` is not a broken task, it is a
//! LIBRARY (spec/libraries.md): a module the task files import, built into
//! the same wasm and executed at VM init - in an order decided here, from
//! the syntax tree, because a module must be in `sys.modules` before
//! another module's body imports it and there is no filesystem to fall
//! back on.
//!
//! The user contract, kept deliberately small:
//! - a task file defines `def scan():` at top level (checked at build on
//!   the syntax tree, so the error names the file, not a runtime fault); a
//!   library file defines none, and gets `io` but not `retain` - a
//!   retained key belongs to a task instance and a library has none;
//! - `io` is predefined in the file's namespace - `io.<TAG>` reads and
//!   writes the same located variables ST references by tag, direction
//!   enforced (writing an input raises). The names are IEC identifiers and
//!   bind CASE-INSENSITIVELY (io.lamp == io.LAMP), matching IEC's own
//!   identifier rules - same for `retain.<KEY>`;
//! - an uncaught exception FAULTs the program with the traceback in the
//!   module's log ring, recoverable by stop+reset like any trap.
//!
//! # The Python parser
//!
//! The Python read users' files with CPython's `ast` (`ast.parse`,
//! `ast.walk`, `ast.literal_eval`). This reads them with Ruff's parser
//! (`ruff_python_parser`/`ruff_python_ast`, crates.io, MIT, Astral's,
//! released with every Ruff release): it parses the whole current grammar
//! (3.14, error-recovering), is told the target version (3.12 here, the
//! oracle's: syntax newer than that is an error, as CPython 3.12 says it
//! is), and is what loop_check in this crate reads Python with too. The
//! alternative, RustPython's `rustpython-parser`, stopped at 0.4 (2024,
//! Python 3.11-era grammar; RustPython itself moved to Ruff's parser).
//!
//! Ruff's tree is not CPython's. What this module reads off it is CPython's
//! shape, rebuilt where they differ ([`Node`]): `ast.walk` is breadth-first
//! over CPython's fields in CPython's order, so which import, which
//! assignment and which `retain` comes first - the line a message names -
//! depends on the shape. An `elif` is a nested `If` in the `orelse`, a
//! dict's keys come before its values, a decorator is its expression, a
//! call's arguments hang off the call, a parameter's default off the
//! `arguments`, and `async def` / `async for` are not `FunctionDef` / `For`.
//! `ast.literal_eval` is [`literal_eval`], on Python's own values
//! ([`PyValue`]: whole numbers of any size, dict keys that are equal when
//! Python says so - `1`, `1.0` and `True` - and the TypeError of an
//! unhashable key).
//!
//! A syntax error's message is `{file}: Python syntax error: {what}
//! ({file}, line {n})`, as `str(SyntaxError)` wrote it; `{what}` is
//! Ruff's text (`Expected ':', found newline`) where CPython had its own
//! (`invalid syntax`, `'(' was never closed`): the module doc of
//! [`SyntaxError`] lists what is kept. Ruff's wording stays, by decision
//! (florin, 2026-12-17: "keep the Ruff's wording"): it is as clear, it
//! names the same line, and a table mapping it back to CPython's would be
//! one more thing to keep in step with two parsers.
//!
//! # Public API
//!
//! - `pub use wasmplc_modkit::gen_layout::SpecError`
//! - `pub enum PyTasksError { Spec(SpecError), Syntax(SyntaxError),
//!   Uncaught(PythonException), Io(std::io::Error) }` - what the Python
//!   raised: SpecError, the SyntaxError `ast.parse` let through, an
//!   exception it did not catch (TypeError, KeyError, OverflowError, ...),
//!   an OSError. `Display` writes `str(exc)`.
//! - `pub struct SyntaxError { pub message: String, pub file_name: String, pub line: Option<usize> }`
//! - `pub struct PythonException { pub type_name: String, pub message: String }`
//! - `pub fn check_scan_contract(py_file: &Path) -> Result<(), PyTasksError>`
//! - `pub fn declares_scan(py_file: &Path) -> Result<bool, PyTasksError>`
//! - `pub fn check_library_contract(py_file: &Path) -> Result<(), PyTasksError>`
//! - `pub fn imports_with_lines(py_file: &Path) -> Result<Vec<(String, usize)>, PyTasksError>`
//! - `pub fn imported_modules(py_file: &Path) -> Result<BTreeSet<String>, PyTasksError>`
//! - `pub fn vm_modules(embed_dir: &Path) -> Option<BTreeSet<String>>`
//! - `pub fn check_imports(py_files: &[PathBuf], library_stems: &BTreeSet<String>,
//!   vm: &BTreeSet<String>) -> Result<(), PyTasksError>`
//! - `pub fn order_libraries(libs: &[PathBuf]) -> Result<Vec<PathBuf>, PyTasksError>`
//! - `pub fn lint_missing_globals(py_file: &Path) -> Result<Vec<String>, PyTasksError>`
//! - `pub struct RetainDecl { pub key: String, pub iec_type: String, pub default: RetainDefault }`
//! - `pub enum RetainDefault { Bool(bool), Int(PyInt), Float(f64) }` and
//!   `pub struct PyInt` (a Python int of any size; `Display` is `str(n)`,
//!   `as_i64()`)
//! - `pub fn parse_retain_decl(py_file: &Path) -> Result<Vec<RetainDecl>, PyTasksError>`
//! - `pub struct PyTask { pub task: String, pub instance: String, pub interval_us: i64, pub file: PathBuf }`
//! - `pub struct RetainField { pub path, pub c_name, pub iec_type, pub key: String, pub default: RetainDefault }`
//! - `pub fn collect_retain_fields(py_tasks: &[PyTask], config_name: &str,
//!   resource_name: &str) -> Result<Vec<RetainField>, PyTasksError>`
//! - `pub fn partition_config(config_model: &Value, py_files: &[PathBuf])
//!   -> Result<(Value, Vec<PyTask>), PyTasksError>`
//! - `pub fn run_mpy_cross(mpy_cross: &Path, py_file: &Path, out: &Path) -> Result<Vec<u8>, PyTasksError>`
//! - `pub fn idle_pou_text() -> &'static str`
//! - `pub struct RetainBinding { pub key: String, pub iec_type: String, pub default: RetainDefault, pub offset: i64 }`
//! - `pub struct PyLib { pub module: String, pub file: PathBuf }`
//! - `pub struct BridgeOptions<'a> { pub heap_kb: i64, pub retain_bindings: &'a [RetainBinding],
//!   pub gate_divisors: &'a BTreeMap<String, i64>, pub py_libs: &'a [PyLib],
//!   pub lib_blobs: &'a [Vec<u8>] }` - the Python's keyword arguments;
//!   `Default` is theirs (48 KB, none).
//! - `pub struct PyTaskMeta { pub name: String, pub interval_us: i64, pub divisor: i64 }`
//! - `pub fn generate_py_bridge(gen_dir: &Path, py_tasks: &[PyTask], mpy_blobs: &[Vec<u8>],
//!   pi_symbols: &[Map<String, Value>], common_ticktime_us: i64, n_iec_tasks: usize,
//!   options: &BridgeOptions) -> Result<(Vec<PyTaskMeta>, Vec<String>), PyTasksError>`
//! - `pub enum PyValue` and `pub fn literal_eval(expr: &Expr) -> Result<PyValue, LiteralError>`,
//!   `PyValue::repr()` - `ast.literal_eval` and `repr` of what it gives.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use wasmplc_modkit::process::Command;

use regex::Regex;
use ruff_python_ast::{
    self as ast, Comprehension, ElifElseClause, ExceptHandler, Expr, ExprContext, FStringPartRef,
    InterpolatedElement, InterpolatedStringElement, InterpolatedStringFormatSpec, Keyword,
    MatchCase, Number, Parameter, Parameters, Pattern, PythonVersion, Stmt, TypeParam, WithItem,
};
use ruff_python_parser::{Mode, ParseOptions};
use ruff_text_size::{Ranged, TextSize};
use serde_json::{Map, Value};
pub use wasmplc_modkit::gen_layout::SpecError;
use wasmplc_modkit::python_text::{float_repr, python_repr, str_repr};

// ---- errors ---------------------------------------------------------------

/// What `ast.parse` raised, as `str(exc)` writes it: `{message} ({file},
/// line {n})`, the file by its name alone (SyntaxError's own basename).
///
/// The message is Ruff's where CPython had its own wording (`Expected
/// ':', found newline` for `expected ':'`). Kept as CPython has them,
/// text and line: a NUL character ("source code string cannot contain
/// null bytes", no file or line), a leading byte-order mark ("invalid
/// non-printable character U+FEFF"), a TabError ("inconsistent use of
/// tabs and spaces in indentation", which Ruff does not raise), and a
/// bracket never closed ("'(' was never closed", on the bracket's line,
/// where Ruff names the end of the file). Ruff's Rust-worded
/// `ParseIntError { .. }` for a number it cannot read is "invalid syntax".
/// The line is CPython's on every case of the golden corpus.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyntaxError {
    pub message: String,
    pub file_name: String,
    pub line: Option<usize>,
}

impl fmt::Display for SyntaxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (self.file_name.is_empty(), self.line) {
            (false, Some(line)) => write!(f, "{} ({}, line {line})", self.message, self.file_name),
            (false, None) => write!(f, "{} ({})", self.message, self.file_name),
            (true, Some(line)) => write!(f, "{} (line {line})", self.message),
            (true, None) => f.write_str(&self.message),
        }
    }
}

/// A Python exception the Python module did not catch - its traceback
/// stopped the build: `TypeError: unhashable type: 'list'`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PythonException {
    pub type_name: String,
    pub message: String,
}

impl PythonException {
    fn new(type_name: &str, message: impl Into<String>) -> Self {
        PythonException {
            type_name: type_name.to_owned(),
            message: message.into(),
        }
    }
}

/// What the Python raised.
#[derive(Debug)]
pub enum PyTasksError {
    /// A SpecError: the build says it and stops (`wasmplc-build: {exc}`).
    Spec(SpecError),
    /// The SyntaxError of a file nothing had parsed before.
    Syntax(SyntaxError),
    /// An exception the Python let through.
    Uncaught(PythonException),
    /// An OSError reading or writing a file.
    Io(std::io::Error),
}

impl fmt::Display for PyTasksError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PyTasksError::Spec(e) => write!(f, "{e}"),
            PyTasksError::Syntax(e) => write!(f, "{e}"),
            PyTasksError::Uncaught(e) => f.write_str(&e.message),
            PyTasksError::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for PyTasksError {}

impl From<SpecError> for PyTasksError {
    fn from(e: SpecError) -> Self {
        PyTasksError::Spec(e)
    }
}

impl From<std::io::Error> for PyTasksError {
    fn from(e: std::io::Error) -> Self {
        PyTasksError::Io(e)
    }
}

fn spec(message: impl Into<String>) -> PyTasksError {
    PyTasksError::Spec(SpecError::new(message))
}

fn key_error(key: &str) -> PyTasksError {
    PyTasksError::Uncaught(PythonException::new("KeyError", str_repr(key)))
}

// ---- names as pathlib has them -----------------------------------------

/// `Path.name`.
fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// `Path.stem`: the name without its last suffix, where a suffix is a dot
/// neither first nor last in the name (`.py` and `x.` have none).
fn stem(path: &Path) -> String {
    let name = file_name(path);
    match name.rfind('.') {
        Some(i) if i > 0 && i < name.len() - 1 => name[..i].to_owned(),
        _ => name,
    }
}

// ---- a Python file, parsed -----------------------------------------------

/// IEC scalar -> (kind, width_bytes). Kind decides the Python conversion:
/// I sign-extends, U zero-extends, F32/F64 are IEEE floats, BOOL is one
/// packed bit. No TIME, DATE/TOD/DT or STRING: each is matiec's own struct
/// (12 and 127 bytes, wasmplc-core/spec/abi.md §6), not a number Python
/// can be handed, so a Python task keeps a duration in a LINT instead.
fn kind_of(iec_type: &str) -> Option<(&'static str, u8)> {
    Some(match iec_type {
        "BOOL" => ("BOOL", 1),
        "SINT" => ("I", 1),
        "INT" => ("I", 2),
        "DINT" => ("I", 4),
        "LINT" => ("I", 8),
        "USINT" => ("U", 1),
        "UINT" => ("U", 2),
        "UDINT" => ("U", 4),
        "ULINT" => ("U", 8),
        "BYTE" => ("U", 1),
        "WORD" => ("U", 2),
        "DWORD" => ("U", 4),
        "LWORD" => ("U", 8),
        "REAL" => ("F32", 4),
        "LREAL" => ("F64", 8),
        _ => return None,
    })
}

/// A file's text as `Path.read_text()` gives it: UTF-8, its line ends
/// made `\n` (universal newlines).
fn read_text(path: &Path) -> Result<String, PyTasksError> {
    let bytes = std::fs::read(path)?;
    let text = String::from_utf8(bytes).map_err(|e| {
        let at = e.utf8_error().valid_up_to();
        let byte = e.as_bytes()[at];
        PyTasksError::Uncaught(PythonException::new(
            "UnicodeDecodeError",
            format!(
                "'utf-8' codec can't decode byte 0x{byte:02x} in position {at}: invalid start byte"
            ),
        ))
    })?;
    Ok(text.replace("\r\n", "\n").replace('\r', "\n"))
}

/// A parsed file: its module and where its lines start.
struct Parsed {
    module: ast::ModModule,
    line_starts: Vec<usize>,
}

impl Parsed {
    /// The 1-based line an offset is on, as CPython's `lineno`.
    fn line(&self, offset: TextSize) -> usize {
        let offset = offset.to_usize();
        match self.line_starts.binary_search(&offset) {
            Ok(i) => i + 1,
            Err(i) => i,
        }
    }

    fn body(&self) -> &[Stmt] {
        &self.module.body
    }
}

fn line_starts(source: &str) -> Vec<usize> {
    let mut starts = vec![0];
    starts.extend(source.match_indices('\n').map(|(i, _)| i + 1));
    starts
}

/// CPython's TabError, which Ruff does not raise: a logical line's
/// indentation measured with a tab as 8 columns and as 1 must compare
/// with the enclosing blocks' the same way (CPython's tokenizer,
/// `indstack`/`altindstack`). The offset of the first line that does not.
fn tab_error(source: &str, tokens: &ast::token::Tokens) -> Option<(TextSize, String)> {
    use ast::token::TokenKind;
    let mut stack: Vec<(usize, usize)> = vec![(0, 0)];
    let mut at_line_start = true;
    for token in tokens.iter() {
        let kind = token.kind();
        match kind {
            TokenKind::Newline => {
                at_line_start = true;
                continue;
            }
            TokenKind::NonLogicalNewline
            | TokenKind::Comment
            | TokenKind::Indent
            | TokenKind::Dedent
            | TokenKind::EndOfFile => continue,
            _ => {}
        }
        if !at_line_start {
            continue;
        }
        at_line_start = false;
        let start = token.range().start().to_usize();
        let line_start = source[..start].rfind('\n').map_or(0, |i| i + 1);
        let (mut col, mut altcol) = (0usize, 0usize);
        for c in source[line_start..start].chars() {
            match c {
                ' ' => {
                    col += 1;
                    altcol += 1;
                }
                '\t' => {
                    col = (col / 8 + 1) * 8;
                    altcol += 1;
                }
                '\x0c' => {
                    col = 0;
                    altcol = 0;
                }
                _ => {}
            }
        }
        let inconsistent = || {
            Some((
                TextSize::try_from(line_start).unwrap_or_default(),
                "inconsistent use of tabs and spaces in indentation".to_owned(),
            ))
        };
        let &(top, alttop) = stack.last().unwrap_or(&(0, 0));
        if col == top {
            if altcol != alttop {
                return inconsistent();
            }
        } else if col > top {
            if altcol <= alttop {
                return inconsistent();
            }
            stack.push((col, altcol));
        } else {
            while stack.len() > 1 && col < stack.last().map_or(0, |s| s.0) {
                stack.pop();
            }
            let &(top, alttop) = stack.last().unwrap_or(&(0, 0));
            if col != top {
                // A dedent to no enclosing level: Ruff's own error says so.
                return None;
            }
            if altcol != alttop {
                return inconsistent();
            }
        }
    }
    None
}

/// The innermost bracket still open at the end of the text, outside
/// f-strings (whose braces CPython reports otherwise): where, and which.
fn unclosed_bracket(tokens: &ast::token::Tokens) -> Option<(TextSize, char)> {
    use ast::token::TokenKind;
    let mut open: Vec<(TextSize, char)> = Vec::new();
    let mut in_string = 0usize;
    for token in tokens.iter() {
        match token.kind() {
            TokenKind::FStringStart | TokenKind::TStringStart => in_string += 1,
            TokenKind::FStringEnd | TokenKind::TStringEnd => {
                in_string = in_string.saturating_sub(1)
            }
            _ if in_string > 0 => {}
            TokenKind::Lpar => open.push((token.range().start(), '(')),
            TokenKind::Lsqb => open.push((token.range().start(), '[')),
            TokenKind::Lbrace => open.push((token.range().start(), '{')),
            TokenKind::Rpar | TokenKind::Rsqb | TokenKind::Rbrace => {
                open.pop();
            }
            _ => {}
        }
    }
    if in_string > 0 {
        return None;
    }
    open.pop()
}

/// `ast.parse(py_file.read_text(), filename=str(py_file))`.
fn parse_file(py_file: &Path) -> Result<Parsed, PyTasksError> {
    let source = read_text(py_file)?;
    parse_source(&source, &file_name(py_file))
}

fn parse_source(source: &str, file_name: &str) -> Result<Parsed, PyTasksError> {
    let line_starts = line_starts(source);
    if source.contains('\0') {
        return Err(PyTasksError::Syntax(SyntaxError {
            message: "source code string cannot contain null bytes".into(),
            file_name: String::new(),
            line: None,
        }));
    }
    // read_text keeps a byte-order mark as U+FEFF, which CPython refuses
    // as the first token of line 1 (Ruff skips it).
    if source.starts_with('\u{feff}') {
        return Err(PyTasksError::Syntax(SyntaxError {
            message: "invalid non-printable character U+FEFF".into(),
            file_name: file_name.to_owned(),
            line: Some(1),
        }));
    }
    let options = ParseOptions::from(Mode::Module).with_target_version(PythonVersion::PY312);
    let parsed = ruff_python_parser::parse_unchecked(source, options);
    // The first error in the text: a syntax error, or syntax 3.12 does not
    // have yet (CPython 3.12 says both are SyntaxErrors).
    let first = parsed
        .errors()
        .iter()
        .map(|e| (e.location.start(), e.error.to_string()))
        .chain(
            parsed
                .unsupported_syntax_errors()
                .iter()
                .map(|e| (e.range.start(), e.to_string())),
        )
        .chain(tab_error(source, parsed.tokens()))
        .min_by_key(|(at, _)| *at)
        .map(|(at, message)| {
            // CPython says a bracket the text never closes where it was
            // opened, over the error its parser met after it (its
            // tokenizer's error replaces a generic one).
            match unclosed_bracket(parsed.tokens()) {
                Some((open_at, bracket)) if open_at <= at => {
                    (open_at, format!("'{bracket}' was never closed"))
                }
                _ => (at, message),
            }
        });
    let line_of = |offset: TextSize| match line_starts.binary_search(&offset.to_usize()) {
        Ok(i) => i + 1,
        Err(i) => i,
    };
    if let Some((at, mut message)) = first {
        // Ruff words a number it cannot read (`0b2`, `1_`) as Rust's
        // ParseIntError; CPython names the literal, said here as its
        // generic error.
        if message.starts_with("ParseIntError") {
            message = "invalid syntax".into();
        }
        return Err(PyTasksError::Syntax(SyntaxError {
            message,
            file_name: file_name.to_owned(),
            line: Some(line_of(at)),
        }));
    }
    let module = match parsed.into_syntax() {
        ast::Mod::Module(module) => module,
        ast::Mod::Expression(_) => unreachable!("parsed as a module"),
    };
    Ok(Parsed {
        module,
        line_starts,
    })
}

// ---- CPython's tree, walked as ast.walk walks it -------------------------

/// A node of CPython's tree, over Ruff's: where Ruff has no node of its
/// own for one of CPython's (the `arguments` of a def, an `elif`'s nested
/// `If`, an f-string's `FormattedValue`), a variant stands for it.
#[derive(Clone, Copy)]
enum Node<'a> {
    Module(&'a [Stmt]),
    Stmt(&'a Stmt),
    Expr(&'a Expr),
    Arguments(&'a Parameters),
    Arg(&'a Parameter),
    Keyword(&'a Keyword),
    Comprehension(&'a Comprehension),
    ExceptHandler(&'a ExceptHandler),
    WithItem(&'a WithItem),
    MatchCase(&'a MatchCase),
    Pattern(&'a Pattern),
    TypeParam(&'a TypeParam),
    /// `elif test: body` and the clauses after it: CPython's `If` in the
    /// `orelse` of the one before.
    Elif(&'a [ElifElseClause]),
    /// `{expression!r:spec}` in an f-string.
    FormattedValue(&'a InterpolatedElement),
    /// A format spec: CPython's `JoinedStr`.
    FormatSpec(&'a InterpolatedStringFormatSpec),
}

fn push_stmts<'a>(body: &'a [Stmt], out: &mut Vec<Node<'a>>) {
    out.extend(body.iter().map(Node::Stmt));
}

fn push_expr<'a>(e: &'a Expr, out: &mut Vec<Node<'a>>) {
    out.push(Node::Expr(e));
}

fn push_opt<'a>(e: Option<&'a Expr>, out: &mut Vec<Node<'a>>) {
    if let Some(e) = e {
        out.push(Node::Expr(e));
    }
}

fn push_exprs<'a>(es: &'a [Expr], out: &mut Vec<Node<'a>>) {
    out.extend(es.iter().map(Node::Expr));
}

fn push_interpolations<'a>(elements: &'a [InterpolatedStringElement], out: &mut Vec<Node<'a>>) {
    for element in elements {
        if let InterpolatedStringElement::Interpolation(e) = element {
            out.push(Node::FormattedValue(e));
        }
    }
}

/// The `orelse` of an `if` or `elif` whose later clauses these are.
fn push_orelse<'a>(clauses: &'a [ElifElseClause], out: &mut Vec<Node<'a>>) {
    match clauses.first() {
        None => {}
        Some(clause) if clause.test.is_some() => out.push(Node::Elif(clauses)),
        Some(clause) => push_stmts(&clause.body, out),
    }
}

fn push_type_params<'a>(params: Option<&'a ast::TypeParams>, out: &mut Vec<Node<'a>>) {
    if let Some(params) = params {
        out.extend(params.type_params.iter().map(Node::TypeParam));
    }
}

/// `ast.iter_child_nodes`: a node's children, its fields in CPython's
/// order (`_fields`), the leaves no node is under left out.
fn children<'a>(node: Node<'a>, out: &mut Vec<Node<'a>>) {
    match node {
        Node::Module(body) => push_stmts(body, out),
        Node::Stmt(stmt) => stmt_children(stmt, out),
        Node::Expr(expr) => expr_children(expr, out),
        Node::Arguments(p) => {
            // posonlyargs, args, vararg, kwonlyargs, kw_defaults, kwarg, defaults
            out.extend(p.posonlyargs.iter().map(|a| Node::Arg(&a.parameter)));
            out.extend(p.args.iter().map(|a| Node::Arg(&a.parameter)));
            if let Some(v) = &p.vararg {
                out.push(Node::Arg(v));
            }
            out.extend(p.kwonlyargs.iter().map(|a| Node::Arg(&a.parameter)));
            for a in p.kwonlyargs.iter() {
                push_opt(a.default.as_deref(), out);
            }
            if let Some(k) = &p.kwarg {
                out.push(Node::Arg(k));
            }
            for a in p.posonlyargs.iter().chain(p.args.iter()) {
                push_opt(a.default.as_deref(), out);
            }
        }
        Node::Arg(a) => push_opt(a.annotation.as_deref(), out),
        Node::Keyword(k) => push_expr(&k.value, out),
        Node::Comprehension(c) => {
            push_expr(&c.target, out);
            push_expr(&c.iter, out);
            push_exprs(&c.ifs, out);
        }
        Node::ExceptHandler(ExceptHandler::ExceptHandler(h)) => {
            push_opt(h.type_.as_deref(), out);
            push_stmts(&h.body, out);
        }
        Node::WithItem(w) => {
            push_expr(&w.context_expr, out);
            push_opt(w.optional_vars.as_deref(), out);
        }
        Node::MatchCase(c) => {
            out.push(Node::Pattern(&c.pattern));
            push_opt(c.guard.as_deref(), out);
            push_stmts(&c.body, out);
        }
        Node::Pattern(p) => match p {
            Pattern::MatchValue(p) => push_expr(&p.value, out),
            Pattern::MatchSingleton(_) | Pattern::MatchStar(_) => {}
            Pattern::MatchSequence(p) => out.extend(p.patterns.iter().map(Node::Pattern)),
            Pattern::MatchMapping(p) => {
                push_exprs(&p.keys, out);
                out.extend(p.patterns.iter().map(Node::Pattern));
            }
            Pattern::MatchClass(p) => {
                push_expr(&p.cls, out);
                out.extend(p.arguments.patterns.iter().map(Node::Pattern));
                out.extend(
                    p.arguments
                        .keywords
                        .iter()
                        .map(|k| Node::Pattern(&k.pattern)),
                );
            }
            Pattern::MatchAs(p) => {
                if let Some(p) = &p.pattern {
                    out.push(Node::Pattern(p));
                }
            }
            Pattern::MatchOr(p) => out.extend(p.patterns.iter().map(Node::Pattern)),
        },
        Node::TypeParam(t) => match t {
            TypeParam::TypeVar(t) => {
                push_opt(t.bound.as_deref(), out);
                push_opt(t.default.as_deref(), out);
            }
            TypeParam::TypeVarTuple(t) => push_opt(t.default.as_deref(), out),
            TypeParam::ParamSpec(t) => push_opt(t.default.as_deref(), out),
        },
        Node::Elif(clauses) => {
            push_opt(clauses[0].test.as_ref(), out);
            push_stmts(&clauses[0].body, out);
            push_orelse(&clauses[1..], out);
        }
        Node::FormattedValue(e) => {
            push_expr(&e.expression, out);
            if let Some(spec) = &e.format_spec {
                out.push(Node::FormatSpec(spec));
            }
        }
        Node::FormatSpec(spec) => push_interpolations(&spec.elements, out),
    }
}

fn stmt_children<'a>(stmt: &'a Stmt, out: &mut Vec<Node<'a>>) {
    match stmt {
        Stmt::FunctionDef(f) => {
            // name, args, body, decorator_list, returns, type_comment, type_params
            out.push(Node::Arguments(&f.parameters));
            push_stmts(&f.body, out);
            out.extend(f.decorator_list.iter().map(|d| Node::Expr(&d.expression)));
            push_opt(f.returns.as_deref(), out);
            push_type_params(f.type_params.as_deref(), out);
        }
        Stmt::ClassDef(c) => {
            // name, bases, keywords, body, decorator_list, type_params
            if let Some(arguments) = &c.arguments {
                push_exprs(&arguments.args, out);
                out.extend(arguments.keywords.iter().map(Node::Keyword));
            }
            push_stmts(&c.body, out);
            out.extend(c.decorator_list.iter().map(|d| Node::Expr(&d.expression)));
            push_type_params(c.type_params.as_deref(), out);
        }
        Stmt::Return(s) => push_opt(s.value.as_deref(), out),
        Stmt::Delete(s) => push_exprs(&s.targets, out),
        Stmt::TypeAlias(s) => {
            push_expr(&s.name, out);
            push_type_params(s.type_params.as_deref(), out);
            push_expr(&s.value, out);
        }
        Stmt::Assign(s) => {
            push_exprs(&s.targets, out);
            push_expr(&s.value, out);
        }
        Stmt::AugAssign(s) => {
            push_expr(&s.target, out);
            push_expr(&s.value, out);
        }
        Stmt::AnnAssign(s) => {
            push_expr(&s.target, out);
            push_expr(&s.annotation, out);
            push_opt(s.value.as_deref(), out);
        }
        Stmt::For(s) => {
            push_expr(&s.target, out);
            push_expr(&s.iter, out);
            push_stmts(&s.body, out);
            push_stmts(&s.orelse, out);
        }
        Stmt::While(s) => {
            push_expr(&s.test, out);
            push_stmts(&s.body, out);
            push_stmts(&s.orelse, out);
        }
        Stmt::If(s) => {
            push_expr(&s.test, out);
            push_stmts(&s.body, out);
            push_orelse(&s.elif_else_clauses, out);
        }
        Stmt::With(s) => {
            out.extend(s.items.iter().map(Node::WithItem));
            push_stmts(&s.body, out);
        }
        Stmt::Match(s) => {
            push_expr(&s.subject, out);
            out.extend(s.cases.iter().map(Node::MatchCase));
        }
        Stmt::Raise(s) => {
            push_opt(s.exc.as_deref(), out);
            push_opt(s.cause.as_deref(), out);
        }
        Stmt::Try(s) => {
            push_stmts(&s.body, out);
            out.extend(s.handlers.iter().map(Node::ExceptHandler));
            push_stmts(&s.orelse, out);
            push_stmts(&s.finalbody, out);
        }
        Stmt::Assert(s) => {
            push_expr(&s.test, out);
            push_opt(s.msg.as_deref(), out);
        }
        Stmt::Expr(s) => push_expr(&s.value, out),
        Stmt::Import(_)
        | Stmt::ImportFrom(_)
        | Stmt::Global(_)
        | Stmt::Nonlocal(_)
        | Stmt::Pass(_)
        | Stmt::Break(_)
        | Stmt::Continue(_)
        | Stmt::IpyEscapeCommand(_) => {}
    }
}

fn expr_children<'a>(expr: &'a Expr, out: &mut Vec<Node<'a>>) {
    match expr {
        Expr::BoolOp(e) => push_exprs(&e.values, out),
        Expr::Named(e) => {
            push_expr(&e.target, out);
            push_expr(&e.value, out);
        }
        Expr::BinOp(e) => {
            push_expr(&e.left, out);
            push_expr(&e.right, out);
        }
        Expr::UnaryOp(e) => push_expr(&e.operand, out),
        Expr::Lambda(e) => {
            if let Some(p) = &e.parameters {
                out.push(Node::Arguments(p));
            }
            push_expr(&e.body, out);
        }
        Expr::If(e) => {
            push_expr(&e.test, out);
            push_expr(&e.body, out);
            push_expr(&e.orelse, out);
        }
        Expr::Dict(e) => {
            // keys (a `**` entry's is None), then values
            for item in &e.items {
                push_opt(item.key.as_ref(), out);
            }
            for item in &e.items {
                push_expr(&item.value, out);
            }
        }
        Expr::Set(e) => push_exprs(&e.elts, out),
        Expr::ListComp(e) => {
            push_expr(&e.elt, out);
            out.extend(e.generators.iter().map(Node::Comprehension));
        }
        Expr::SetComp(e) => {
            push_expr(&e.elt, out);
            out.extend(e.generators.iter().map(Node::Comprehension));
        }
        Expr::Generator(e) => {
            push_expr(&e.elt, out);
            out.extend(e.generators.iter().map(Node::Comprehension));
        }
        Expr::DictComp(e) => {
            push_opt(e.key.as_deref(), out);
            push_expr(&e.value, out);
            out.extend(e.generators.iter().map(Node::Comprehension));
        }
        Expr::Await(e) => push_expr(&e.value, out),
        Expr::Yield(e) => push_opt(e.value.as_deref(), out),
        Expr::YieldFrom(e) => push_expr(&e.value, out),
        Expr::Compare(e) => push_exprs(&e.operands, out),
        Expr::Call(e) => {
            push_expr(&e.func, out);
            push_exprs(&e.arguments.args, out);
            out.extend(e.arguments.keywords.iter().map(Node::Keyword));
        }
        Expr::FString(e) => {
            for part in e.value.iter() {
                if let FStringPartRef::FString(f) = part {
                    push_interpolations(&f.elements, out);
                }
            }
        }
        Expr::TString(e) => {
            for t in e.value.iter() {
                push_interpolations(&t.elements, out);
            }
        }
        Expr::Attribute(e) => push_expr(&e.value, out),
        Expr::Subscript(e) => {
            push_expr(&e.value, out);
            push_expr(&e.slice, out);
        }
        Expr::Starred(e) => push_expr(&e.value, out),
        Expr::List(e) => push_exprs(&e.elts, out),
        Expr::Tuple(e) => push_exprs(&e.elts, out),
        Expr::Slice(e) => {
            push_opt(e.lower.as_deref(), out);
            push_opt(e.upper.as_deref(), out);
            push_opt(e.step.as_deref(), out);
        }
        Expr::StringLiteral(_)
        | Expr::BytesLiteral(_)
        | Expr::NumberLiteral(_)
        | Expr::BooleanLiteral(_)
        | Expr::NoneLiteral(_)
        | Expr::EllipsisLiteral(_)
        | Expr::Name(_)
        | Expr::IpyEscapeCommand(_) => {}
    }
}

/// `ast.walk(node)`: the node and everything under it, breadth first.
fn walk(root: Node<'_>) -> Vec<Node<'_>> {
    let mut order = Vec::new();
    let mut queue = VecDeque::from([root]);
    let mut kids = Vec::new();
    while let Some(node) = queue.pop_front() {
        order.push(node);
        kids.clear();
        children(node, &mut kids);
        queue.extend(kids.iter().copied());
    }
    order
}

/// `isinstance(node, ast.FunctionDef)`: a `def`, not an `async def`.
fn function_def<'a>(node: &Node<'a>) -> Option<&'a ast::StmtFunctionDef> {
    match node {
        Node::Stmt(Stmt::FunctionDef(f)) if !f.is_async => Some(f),
        _ => None,
    }
}

/// The targets of an Assign, AugAssign, AnnAssign or (`with_for`) For -
/// the Python's `node.targets if Assign else [node.target]`.
fn assignment_targets(stmt: &Stmt, with_for: bool) -> &[Expr] {
    match stmt {
        Stmt::Assign(s) => &s.targets,
        Stmt::AugAssign(s) => std::slice::from_ref(&*s.target),
        Stmt::AnnAssign(s) => std::slice::from_ref(&*s.target),
        Stmt::For(s) if with_for && !s.is_async => std::slice::from_ref(&*s.target),
        _ => &[],
    }
}

fn name_target(e: &Expr) -> Option<&ast::ExprName> {
    match e {
        Expr::Name(n) => Some(n),
        _ => None,
    }
}

// ---- the contracts ---------------------------------------------------------

/// The syntax error of a task or library file, as a build error naming it.
fn parse_or_spec(py_file: &Path) -> Result<Parsed, PyTasksError> {
    match parse_file(py_file) {
        Err(PyTasksError::Syntax(e)) => Err(spec(format!(
            "{}: Python syntax error: {e}",
            file_name(py_file)
        ))),
        other => other,
    }
}

/// Build-time validation of the one thing the bridge will call: a
/// top-level `def scan()` taking no required arguments. The tree is read
/// on the build server, so a missing or mis-shaped scan is a build error
/// naming the file rather than a FAULT at activation.
pub fn check_scan_contract(py_file: &Path) -> Result<(), PyTasksError> {
    let tree = parse_or_spec(py_file)?;
    let name = file_name(py_file);
    for node in tree.body() {
        if let Stmt::FunctionDef(f) = node {
            if f.is_async || f.name.as_str() != "scan" {
                continue;
            }
            let a = &f.parameters;
            let defaults = a
                .posonlyargs
                .iter()
                .chain(a.args.iter())
                .filter(|p| p.default.is_some())
                .count();
            let required = a.args.len() as i64 - defaults as i64;
            if required > 0 || !a.posonlyargs.is_empty() || !a.kwonlyargs.is_empty() {
                return Err(spec(format!(
                    "{name}: scan() must be callable with no \
                     arguments - the runtime calls it bare, once per task \
                     interval"
                )));
            }
            return Ok(());
        }
    }
    Err(spec(format!(
        "{name}: no top-level `def scan():` - that function is \
         the task body the runtime calls every interval. A file WITHOUT \
         one is a library other files import (spec/libraries.md), and \
         nothing schedules a library: remove the task instance whose pou \
         is {} to make it one.",
        str_repr(&stem(py_file))
    )))
}

/// The discriminator (spec/libraries.md §1): a `.py` with a top-level
/// `def scan():` is a TASK, one without is a LIBRARY - a module other
/// files import, built and never scheduled.
///
/// A file that does not PARSE is neither, and says so: "this file has a
/// syntax error" must never be read as "this file is a library", which
/// would turn a typo into a silently unscheduled task.
pub fn declares_scan(py_file: &Path) -> Result<bool, PyTasksError> {
    let tree = parse_or_spec(py_file)?;
    Ok(tree
        .body()
        .iter()
        .any(|n| matches!(n, Stmt::FunctionDef(f) if !f.is_async && f.name.as_str() == "scan")))
}

/// What a library file may not do (spec/libraries.md §5, D1/D2).
///
/// `io` is injected into a library exactly as into a task - it is the
/// DEVICE's process image, not the task's, and a library that scales a
/// sensor is the natural case. `retain` is not: a retained key is
/// instance-scoped (RES0.<INSTANCE>.<KEY>, collect_retain_fields) and a
/// library has no instance, so "which instance owns this key" has no
/// answer. Both halves are refused HERE, by name, rather than left to
/// fault on the device: a `RETAIN = {...}` that silently retained nothing
/// and a `retain.total` that raises NameError mid-scan are both worse than
/// a build error.
pub fn check_library_contract(py_file: &Path) -> Result<(), PyTasksError> {
    let tree = parse_file(py_file)?;
    let name = file_name(py_file);
    for node in tree.body() {
        if matches!(node, Stmt::Assign(_) | Stmt::AnnAssign(_))
            && assignment_targets(node, false)
                .iter()
                .any(|t| name_target(t).is_some_and(|n| n.id.as_str() == "RETAIN"))
        {
            return Err(spec(format!(
                "{name}: a library file cannot declare RETAIN - a \
                 retained key belongs to a task INSTANCE \
                 (RES0.<INSTANCE>.<KEY>) and a library has none. \
                 Declare the key in the task file that owns it, and pass \
                 the value in and out."
            )));
        }
    }
    let nodes = walk(Node::Module(tree.body()));
    // Every name the file itself binds - if `retain` is one of them the
    // user means their own variable, and that is their business.
    let mut bound: BTreeSet<String> = BTreeSet::new();
    for node in &nodes {
        if let Node::Stmt(stmt) = node {
            for t in assignment_targets(stmt, true) {
                if let Some(n) = name_target(t) {
                    bound.insert(n.id.to_string());
                }
            }
        }
    }
    for node in &nodes {
        if let Some(f) = function_def(node) {
            bound.insert(f.name.to_string());
            for a in f
                .parameters
                .args
                .iter()
                .chain(f.parameters.kwonlyargs.iter())
            {
                bound.insert(a.parameter.name.to_string());
            }
        } else if let Node::Stmt(Stmt::Import(ast::StmtImport { names, .. }))
        | Node::Stmt(Stmt::ImportFrom(ast::StmtImportFrom { names, .. })) = node
        {
            for a in names {
                bound.insert(match &a.asname {
                    Some(asname) => asname.to_string(),
                    None => top_level(a.name.as_str()).to_owned(),
                });
            }
        }
    }
    for node in &nodes {
        if let Node::Expr(Expr::Name(n)) = node {
            if n.id.as_str() == "retain" && n.ctx == ExprContext::Load && !bound.contains("retain")
            {
                return Err(spec(format!(
                    "{name}:{}: `retain` is not defined in a \
                     library - retained keys are instance-scoped and a library \
                     has no instance. Read and write them in the task file, and \
                     pass the value to this function.",
                    tree.line(n.range().start())
                )));
            }
        }
    }
    Ok(())
}

/// `name.split(".")[0]`.
fn top_level(name: &str) -> &str {
    name.split('.').next().unwrap_or(name)
}

/// Every import in a file as (top-level module name, line). `import a.b`
/// and `from a import x` both name `a`; a RELATIVE import is refused,
/// because a project is a flat directory of files and there is no package
/// for `.` to mean.
///
/// The LINE is what makes the import check worth having: "this program
/// imports something that does not exist" is only actionable if it says
/// where.
pub fn imports_with_lines(py_file: &Path) -> Result<Vec<(String, usize)>, PyTasksError> {
    let tree = parse_file(py_file)?;
    let mut out = Vec::new();
    for node in walk(Node::Module(tree.body())) {
        match node {
            Node::Stmt(Stmt::Import(s)) => {
                let line = tree.line(s.range().start());
                out.extend(
                    s.names
                        .iter()
                        .map(|a| (top_level(a.name.as_str()).to_owned(), line)),
                );
            }
            Node::Stmt(Stmt::ImportFrom(s)) => {
                let line = tree.line(s.range().start());
                if s.level != 0 {
                    return Err(spec(format!(
                        "{}:{line}: relative import - a project is \
                         a flat set of files, not a package. Import the module by \
                         name (`import scale`).",
                        file_name(py_file)
                    )));
                }
                if let Some(module) = s.module.as_ref().filter(|m| !m.as_str().is_empty()) {
                    out.push((top_level(module.as_str()).to_owned(), line));
                }
            }
            _ => {}
        }
    }
    Ok(out)
}

/// The top-level module names a file imports, without the lines.
pub fn imported_modules(py_file: &Path) -> Result<BTreeSet<String>, PyTasksError> {
    Ok(imports_with_lines(py_file)?
        .into_iter()
        .map(|(name, _)| name)
        .collect())
}

/// The module list is read from the embed tree the build actually
/// compiles. Falling back to a guessed list would be worse than not
/// checking: it would refuse a legal `import` on a tree that has it.
/// (Python's `\s` takes the separators U+001C..U+001F too.)
fn module_def_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"#define[\s\x1c-\x1f]+MODULE_DEF_\w+[\s\x1c-\x1f]+\{[\s\x1c-\x1f]*MP_ROM_QSTR\(MP_QSTR_(\w+)\)",
        )
        .expect("the pattern is valid")
    })
}

/// What `import` can find inside the module, besides the project's own
/// files: the modules MicroPython's build registered, read out of the
/// embed tree's generated `genhdr/moduledefs.h`.
///
/// Read rather than assumed, because it is a CONFIG - wasmplc-toolchain/wasmplc-build/mpy's
/// mpconfigport.h currently leaves `sys`, `time` and the rest off, so the
/// answer today is essentially `builtins` and `gc`; enabling one must not
/// need this file edited too.
///
/// None when the header cannot be read at all - the caller then skips the
/// check instead of refusing imports it cannot judge.
pub fn vm_modules(embed_dir: &Path) -> Option<BTreeSet<String>> {
    let bytes = std::fs::read(embed_dir.join("genhdr").join("moduledefs.h")).ok()?;
    let text = String::from_utf8_lossy(&bytes)
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    Some(
        module_def_re()
            .captures_iter(&text)
            .map(|c| c[1].to_owned())
            .collect(),
    )
}

/// Refuse an import nothing can resolve, at BUILD time.
///
/// A WasmPLC program has no filesystem and no import path: `import X`
/// finds a module the build registered or it raises ImportError. That
/// happens at VM init, so today's failure is a FAULT on the first scan of
/// a program the user already deployed - measured, `import math` in a
/// library, traceback naming the file and line. Everything needed to say
/// so at build time is right here, and this is the wrong error to learn
/// about from a device.
pub fn check_imports(
    py_files: &[PathBuf],
    library_stems: &BTreeSet<String>,
    vm: &BTreeSet<String>,
) -> Result<(), PyTasksError> {
    let known: BTreeSet<String> = library_stems
        .iter()
        .chain(vm.iter())
        .map(|s| s.to_lowercase())
        .collect();
    for f in py_files {
        for (name, line) in imports_with_lines(f)? {
            if known.contains(&name.to_lowercase()) {
                continue;
            }
            let available = if library_stems.is_empty() {
                "(none yet)".to_owned()
            } else {
                library_stems.iter().cloned().collect::<Vec<_>>().join(", ")
            };
            let runtime = if vm.is_empty() {
                "none".to_owned()
            } else {
                vm.iter().cloned().collect::<Vec<_>>().join(", ")
            };
            return Err(spec(format!(
                "{}:{line}: no module {} - a program can import its \
                 own library files and nothing else, and an import it cannot \
                 resolve is an ImportError at ACTIVATION, on the device. \
                 This project's library files: {available}. \
                 (The runtime's own modules: {runtime}.)",
                file_name(f),
                str_repr(&name)
            )));
        }
    }
    Ok(())
}

/// Library files in the order the VM must run them: a module has to be in
/// `sys.modules` before another module's body imports it, and there is no
/// filesystem to fall back on when it is not.
///
/// So the order is decided HERE, at build time, and a cycle is a BUILD
/// error naming both files. A runtime that discovered its own load order
/// would fail on the device instead, which is the wrong place for it - and
/// "ImportError: module not found" mid-activation says nothing about which
/// two files disagree.
///
/// Deterministic: dependencies first, and ties in the order the files were
/// given. An import that names no project library orders nothing - whether
/// it resolves at all is `check_imports`' business, and with this port's
/// module set the answer is usually no.
pub fn order_libraries(libs: &[PathBuf]) -> Result<Vec<PathBuf>, PyTasksError> {
    // By stem, the last file of a stem standing for it (a dict's).
    let mut by_stem: BTreeMap<String, &PathBuf> = BTreeMap::new();
    for f in libs {
        by_stem.insert(stem(f), f);
    }
    let mut deps: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for f in libs {
        let own = stem(f);
        let wanted: Vec<String> = imported_modules(f)?
            .into_iter()
            .filter(|m| by_stem.contains_key(m) && *m != own)
            .collect();
        deps.insert(own, wanted);
    }
    let mut order: Vec<PathBuf> = Vec::new();
    // 1 = on the stack, 2 = emitted
    let mut state: BTreeMap<String, u8> = BTreeMap::new();

    fn visit(
        stem: &str,
        path: &mut Vec<String>,
        by_stem: &BTreeMap<String, &PathBuf>,
        deps: &BTreeMap<String, Vec<String>>,
        state: &mut BTreeMap<String, u8>,
        order: &mut Vec<PathBuf>,
    ) -> Result<(), PyTasksError> {
        match state.get(stem) {
            Some(2) => return Ok(()),
            Some(1) => {
                let from = path.iter().position(|s| s == stem).unwrap_or(0);
                let cycle: Vec<String> = path[from..]
                    .iter()
                    .map(String::as_str)
                    .chain([stem])
                    .map(|s| file_name(by_stem[s]))
                    .collect();
                return Err(spec(format!(
                    "circular import between library files: {} - break the cycle by moving \
                     what they share into a third file",
                    cycle.join(" -> ")
                )));
            }
            _ => {}
        }
        state.insert(stem.to_owned(), 1);
        path.push(stem.to_owned());
        for dep in &deps[stem] {
            visit(dep, path, by_stem, deps, state, order)?;
        }
        path.pop();
        state.insert(stem.to_owned(), 2);
        order.push(by_stem[stem].clone());
        Ok(())
    }

    for f in libs {
        visit(
            &stem(f),
            &mut Vec::new(),
            &by_stem,
            &deps,
            &mut state,
            &mut order,
        )?;
    }
    Ok(order)
}

/// The classic scan-persistent-state mistake, caught at build time: a
/// module-level name assigned inside a function WITHOUT a `global`
/// declaration is a fresh LOCAL for that whole function body - reading it
/// first faults the running program with `NameError: local variable
/// referenced before assignment`, and even a write-only use silently
/// updates a value nothing else ever sees. Warnings (not errors): a
/// deliberately shadowing local is legal Python, just almost never what a
/// task file means - each message says how to silence it either way.
pub fn lint_missing_globals(py_file: &Path) -> Result<Vec<String>, PyTasksError> {
    let tree = match parse_file(py_file) {
        Ok(tree) => tree,
        // check_scan_contract owns reporting syntax errors
        Err(PyTasksError::Syntax(_)) => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let module_names: BTreeSet<&str> = tree
        .body()
        .iter()
        .filter(|s| matches!(s, Stmt::Assign(_) | Stmt::AugAssign(_) | Stmt::AnnAssign(_)))
        .flat_map(|s| assignment_targets(s, false))
        .filter_map(name_target)
        .map(|n| n.id.as_str())
        .collect();
    if module_names.is_empty() {
        return Ok(Vec::new());
    }
    let name = file_name(py_file);
    let mut warnings = Vec::new();
    for node in walk(Node::Module(tree.body())) {
        let Some(func) = function_def(&node) else {
            continue;
        };
        let inside = walk(node);
        let declared_global: BTreeSet<&str> = inside
            .iter()
            .filter_map(|n| match n {
                Node::Stmt(Stmt::Global(g)) => Some(g.names.iter().map(|n| n.as_str())),
                _ => None,
            })
            .flatten()
            .collect();
        let mut flagged: BTreeSet<&str> = BTreeSet::new();
        for n in &inside {
            let Node::Stmt(stmt) = n else { continue };
            for t in assignment_targets(stmt, true) {
                let Some(target) = name_target(t) else {
                    continue;
                };
                let id = target.id.as_str();
                if module_names.contains(id)
                    && !declared_global.contains(id)
                    && !flagged.contains(id)
                {
                    flagged.insert(id);
                    let f = func.name.as_str();
                    warnings.push(format!(
                        "{name}:{}: '{id}' is assigned inside \
                         {f}() without `global {id}` - the assignment makes \
                         it a fresh local (reading it first is a NameError FAULT at \
                         runtime, and the module-level '{id}' never changes). Add \
                         `global {id}` at the top of {f}(), or rename the \
                         local if the shadowing is deliberate.",
                        tree.line(target.range().start())
                    ));
                }
            }
        }
    }
    Ok(warnings)
}

// ---- Python's values, as ast.literal_eval gives them ---------------------

/// A Python int of any size, as a literal writes it: its sign and its
/// decimal digits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PyInt {
    negative: bool,
    /// The magnitude's decimal digits, no leading zero ("0" for zero).
    digits: String,
}

impl PyInt {
    pub fn from_i64(n: i64) -> PyInt {
        PyInt {
            negative: n < 0,
            digits: n.unsigned_abs().to_string(),
        }
    }

    fn from_u64(n: u64) -> PyInt {
        PyInt {
            negative: false,
            digits: n.to_string(),
        }
    }

    /// A literal's value: `123`, `0x_FF`, `0o17`, `0b101`, any size.
    fn from_literal(int: &ast::Int) -> PyInt {
        if let Some(n) = int.as_u64() {
            return PyInt::from_u64(n);
        }
        let token = int.to_string().replace('_', "").to_lowercase();
        let (radix, body) = match token.get(..2) {
            Some("0x") => (16, &token[2..]),
            Some("0o") => (8, &token[2..]),
            Some("0b") => (2, &token[2..]),
            _ => (10, token.as_str()),
        };
        // The magnitude in base 10^9 limbs, least significant first.
        let mut limbs: Vec<u64> = vec![0];
        for c in body.chars() {
            let digit = c.to_digit(radix).unwrap_or(0) as u64;
            let mut carry = digit;
            for limb in limbs.iter_mut() {
                let v = *limb * radix as u64 + carry;
                *limb = v % 1_000_000_000;
                carry = v / 1_000_000_000;
            }
            while carry > 0 {
                limbs.push(carry % 1_000_000_000);
                carry /= 1_000_000_000;
            }
        }
        let mut digits = limbs.last().copied().unwrap_or(0).to_string();
        for limb in limbs.iter().rev().skip(1) {
            digits.push_str(&format!("{limb:09}"));
        }
        PyInt {
            negative: false,
            digits,
        }
    }

    fn is_zero(&self) -> bool {
        self.digits == "0"
    }

    fn negated(&self) -> PyInt {
        PyInt {
            negative: !self.negative && !self.is_zero(),
            digits: self.digits.clone(),
        }
    }

    /// `float(n)`, correctly rounded; None where Python raises
    /// OverflowError ("int too large to convert to float").
    fn to_f64(&self) -> Option<f64> {
        let f: f64 = self.to_string().parse().ok()?;
        f.is_finite().then_some(f)
    }

    /// `n == f`, exactly, as Python compares an int with a float.
    fn equals_float(&self, f: f64) -> bool {
        f.is_finite() && f.fract() == 0.0 && PyInt::from_float_exact(f) == *self
    }

    /// The whole number a finite float is, `int(f)` truncating.
    fn from_float_exact(f: f64) -> PyInt {
        let t = f.trunc();
        let text = format!("{:.0}", t.abs());
        PyInt {
            negative: t < 0.0 && text != "0",
            digits: text,
        }
    }

    /// The value, where it fits an i64.
    pub fn as_i64(&self) -> Option<i64> {
        self.to_string().parse().ok()
    }
}

impl fmt::Display for PyInt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.negative {
            f.write_str("-")?;
        }
        f.write_str(&self.digits)
    }
}

/// A value `ast.literal_eval` gives.
#[derive(Clone, Debug, PartialEq)]
pub enum PyValue {
    None,
    Bool(bool),
    Int(PyInt),
    Float(f64),
    Complex(f64, f64),
    Str(String),
    Bytes(Vec<u8>),
    Ellipsis,
    Tuple(Vec<PyValue>),
    List(Vec<PyValue>),
    /// In the order its elements were first given (CPython's set iterates
    /// in hash order, so a set's `repr` here may order it otherwise).
    Set(Vec<PyValue>),
    /// In insertion order, a key equal to an earlier one updating that
    /// one's value, as a dict does.
    Dict(Vec<(PyValue, PyValue)>),
}

/// `repr()` of a float inside a complex: the shortest digits, no `.0`.
fn complex_part(f: f64) -> String {
    let r = float_repr(f);
    match r.strip_suffix(".0") {
        Some(whole) => whole.to_owned(),
        None => r,
    }
}

/// `repr(b)` of bytes.
fn bytes_repr(b: &[u8]) -> String {
    let quote = if b.contains(&b'\'') && !b.contains(&b'"') {
        b'"'
    } else {
        b'\''
    };
    let mut out = String::from("b");
    out.push(quote as char);
    for &c in b {
        match c {
            b'\\' => out.push_str("\\\\"),
            b'\t' => out.push_str("\\t"),
            b'\n' => out.push_str("\\n"),
            b'\r' => out.push_str("\\r"),
            c if c == quote => {
                out.push('\\');
                out.push(c as char);
            }
            c if !(0x20..0x7f).contains(&c) => out.push_str(&format!("\\x{c:02x}")),
            c => out.push(c as char),
        }
    }
    out.push(quote as char);
    out
}

impl PyValue {
    /// `repr(value)`.
    pub fn repr(&self) -> String {
        let join = |items: &[PyValue]| {
            items
                .iter()
                .map(PyValue::repr)
                .collect::<Vec<_>>()
                .join(", ")
        };
        match self {
            PyValue::None => "None".into(),
            PyValue::Bool(true) => "True".into(),
            PyValue::Bool(false) => "False".into(),
            PyValue::Int(n) => n.to_string(),
            PyValue::Float(f) => float_repr(*f),
            PyValue::Complex(re, im) => {
                if *re == 0.0 && re.is_sign_positive() {
                    format!("{}j", complex_part(*im))
                } else {
                    let im_text = complex_part(*im);
                    let sign = if im_text.starts_with('-') { "" } else { "+" };
                    format!("({}{sign}{im_text}j)", complex_part(*re))
                }
            }
            PyValue::Str(s) => str_repr(s),
            PyValue::Bytes(b) => bytes_repr(b),
            PyValue::Ellipsis => "Ellipsis".into(),
            PyValue::Tuple(items) if items.len() == 1 => format!("({},)", items[0].repr()),
            PyValue::Tuple(items) => format!("({})", join(items)),
            PyValue::List(items) => format!("[{}]", join(items)),
            PyValue::Set(items) if items.is_empty() => "set()".into(),
            PyValue::Set(items) => format!("{{{}}}", join(items)),
            PyValue::Dict(items) => format!(
                "{{{}}}",
                items
                    .iter()
                    .map(|(k, v)| format!("{}: {}", k.repr(), v.repr()))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        }
    }

    /// The type a TypeError names when this cannot be hashed (a tuple's
    /// first element that cannot).
    fn unhashable(&self) -> Option<&'static str> {
        match self {
            PyValue::List(_) => Some("list"),
            PyValue::Dict(_) => Some("dict"),
            PyValue::Set(_) => Some("set"),
            PyValue::Tuple(items) => items.iter().find_map(PyValue::unhashable),
            _ => None,
        }
    }

    /// A number as Python compares numbers: (real, imaginary), with the
    /// int kept whole where it is one.
    fn number(&self) -> Option<(Option<PyInt>, f64, f64)> {
        match self {
            PyValue::Bool(b) => Some((Some(PyInt::from_i64(*b as i64)), *b as i64 as f64, 0.0)),
            PyValue::Int(n) => Some((Some(n.clone()), n.to_f64().unwrap_or(f64::NAN), 0.0)),
            PyValue::Float(f) => Some((None, *f, 0.0)),
            PyValue::Complex(re, im) => Some((None, *re, *im)),
            _ => None,
        }
    }

    /// `a == b` for the hashable values a dict key or set element is.
    fn python_eq(&self, other: &PyValue) -> bool {
        if let (Some((ia, ra, ja)), Some((ib, rb, jb))) = (self.number(), other.number()) {
            return match (ia, ib) {
                (Some(a), Some(b)) => a == b,
                (Some(a), None) => jb == 0.0 && a.equals_float(rb),
                (None, Some(b)) => ja == 0.0 && b.equals_float(ra),
                (None, None) => ra == rb && ja == jb,
            };
        }
        match (self, other) {
            (PyValue::None, PyValue::None) | (PyValue::Ellipsis, PyValue::Ellipsis) => true,
            (PyValue::Str(a), PyValue::Str(b)) => a == b,
            (PyValue::Bytes(a), PyValue::Bytes(b)) => a == b,
            (PyValue::Tuple(a), PyValue::Tuple(b)) => {
                a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.python_eq(y))
            }
            _ => false,
        }
    }
}

/// Why `ast.literal_eval` gave no value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LiteralError {
    /// ValueError: a node that is not a literal ("malformed node or string").
    Malformed,
    /// What literal_eval let through: TypeError for an unhashable key,
    /// OverflowError for an int no float holds.
    Uncaught(PythonException),
}

fn unhashable_error(v: &PyValue) -> Result<(), LiteralError> {
    match v.unhashable() {
        Some(type_name) => Err(LiteralError::Uncaught(PythonException::new(
            "TypeError",
            format!("unhashable type: '{type_name}'"),
        ))),
        None => Ok(()),
    }
}

fn overflow() -> LiteralError {
    LiteralError::Uncaught(PythonException::new(
        "OverflowError",
        "int too large to convert to float",
    ))
}

/// `ast.literal_eval(node)`: Python 3.12's, node for node.
pub fn literal_eval(expr: &Expr) -> Result<PyValue, LiteralError> {
    match expr {
        Expr::StringLiteral(s) => Ok(PyValue::Str(s.value.to_str().to_owned())),
        Expr::BytesLiteral(b) => Ok(PyValue::Bytes(b.value.bytes().collect())),
        Expr::NumberLiteral(_) => convert_num(expr),
        Expr::BooleanLiteral(b) => Ok(PyValue::Bool(b.value)),
        Expr::NoneLiteral(_) => Ok(PyValue::None),
        Expr::EllipsisLiteral(_) => Ok(PyValue::Ellipsis),
        Expr::Tuple(t) => Ok(PyValue::Tuple(
            t.elts.iter().map(literal_eval).collect::<Result<_, _>>()?,
        )),
        Expr::List(l) => Ok(PyValue::List(
            l.elts.iter().map(literal_eval).collect::<Result<_, _>>()?,
        )),
        Expr::Set(s) => {
            let mut items: Vec<PyValue> = Vec::new();
            for e in &s.elts {
                let v = literal_eval(e)?;
                unhashable_error(&v)?;
                if !items.iter().any(|x| x.python_eq(&v)) {
                    items.push(v);
                }
            }
            Ok(PyValue::Set(items))
        }
        Expr::Call(c)
            if matches!(&*c.func, Expr::Name(n) if n.id.as_str() == "set")
                && c.arguments.args.is_empty()
                && c.arguments.keywords.is_empty() =>
        {
            Ok(PyValue::Set(Vec::new()))
        }
        Expr::Dict(d) => {
            // zip(map(_convert, keys), map(_convert, values)) into dict():
            // a key, its value, then the insertion that hashes the key.
            let mut items: Vec<(PyValue, PyValue)> = Vec::new();
            for item in &d.items {
                let key = match &item.key {
                    Some(k) => literal_eval(k)?,
                    None => return Err(LiteralError::Malformed),
                };
                let value = literal_eval(&item.value)?;
                unhashable_error(&key)?;
                match items.iter_mut().find(|(k, _)| k.python_eq(&key)) {
                    Some((_, v)) => *v = value,
                    None => items.push((key, value)),
                }
            }
            Ok(PyValue::Dict(items))
        }
        Expr::BinOp(b) if matches!(b.op, ast::Operator::Add | ast::Operator::Sub) => {
            let left = convert_signed_num(&b.left)?;
            let right = convert_num(&b.right)?;
            if let PyValue::Complex(re, im) = right {
                let real = match &left {
                    PyValue::Int(n) => Some(n.to_f64().ok_or_else(overflow)?),
                    PyValue::Float(f) => Some(*f),
                    _ => None,
                };
                if let Some(real) = real {
                    return Ok(if b.op == ast::Operator::Add {
                        PyValue::Complex(real + re, 0.0 + im)
                    } else {
                        PyValue::Complex(real - re, 0.0 - im)
                    });
                }
            }
            convert_signed_num(expr)
        }
        _ => convert_signed_num(expr),
    }
}

/// `_convert_num`: an int, float or complex constant, nothing else.
fn convert_num(expr: &Expr) -> Result<PyValue, LiteralError> {
    match expr {
        Expr::NumberLiteral(n) => Ok(match &n.value {
            Number::Int(i) => PyValue::Int(PyInt::from_literal(i)),
            Number::Float(f) => PyValue::Float(*f),
            Number::Complex { real, imag } => PyValue::Complex(*real, *imag),
        }),
        _ => Err(LiteralError::Malformed),
    }
}

/// `_convert_signed_num`: a number constant, or `+`/`-` of one.
fn convert_signed_num(expr: &Expr) -> Result<PyValue, LiteralError> {
    if let Expr::UnaryOp(u) = expr {
        if matches!(u.op, ast::UnaryOp::UAdd | ast::UnaryOp::USub) {
            let operand = convert_num(&u.operand)?;
            if u.op == ast::UnaryOp::UAdd {
                return Ok(operand);
            }
            return Ok(match operand {
                PyValue::Int(n) => PyValue::Int(n.negated()),
                PyValue::Float(f) => PyValue::Float(-f),
                PyValue::Complex(re, im) => PyValue::Complex(-re, -im),
                other => other,
            });
        }
    }
    convert_num(expr)
}

/// `str.isidentifier()`: a letter (XID_Start) or `_`, then XID_Continue.
fn is_identifier(s: &str) -> bool {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) if c == '_' || unicode_ident::is_xid_start(c) => {
            chars.all(unicode_ident::is_xid_continue)
        }
        _ => false,
    }
}

// ---- RETAIN ----------------------------------------------------------------

/// A RETAIN key's cold default: a bool, an int or a float, as declared
/// (an int stays an int for a REAL).
#[derive(Clone, Debug, PartialEq)]
pub enum RetainDefault {
    Bool(bool),
    Int(PyInt),
    Float(f64),
}

impl RetainDefault {
    /// `repr(default)`.
    pub fn repr(&self) -> String {
        match self {
            RetainDefault::Bool(b) => PyValue::Bool(*b).repr(),
            RetainDefault::Int(n) => n.to_string(),
            RetainDefault::Float(f) => float_repr(*f),
        }
    }
}

/// One key of a task file's RETAIN declaration.
#[derive(Clone, Debug, PartialEq)]
pub struct RetainDecl {
    pub key: String,
    pub iec_type: String,
    pub default: RetainDefault,
}

/// The RETAIN declaration: a LITERAL dict at the file's top level -
///
/// ```text
/// RETAIN = {"total": ("DINT", 5), "rate": "REAL"}
/// ```
///
/// Value is an IEC scalar type name, or (type, cold_default). Literal-only
/// and read off the tree at build time, because migration by path+type
/// (wasmplc-core/spec/abi.md §5) needs a static layout - a key created at
/// runtime could not survive an online change, so it cannot exist. Returns
/// [{key, type, default}] in declaration order.
pub fn parse_retain_decl(py_file: &Path) -> Result<Vec<RetainDecl>, PyTasksError> {
    let tree = parse_file(py_file)?;
    let name = file_name(py_file);
    let mut decl = None;
    for node in tree.body() {
        if let Stmt::Assign(a) = node {
            if a.targets.len() == 1
                && name_target(&a.targets[0]).is_some_and(|n| n.id.as_str() == "RETAIN")
            {
                decl = Some(&*a.value);
            }
        }
    }
    let Some(decl) = decl else {
        return Ok(Vec::new());
    };
    let raw = match literal_eval(decl) {
        Ok(raw) => raw,
        Err(LiteralError::Malformed) => {
            return Err(spec(format!(
                "{name}: RETAIN must be a literal dict - the layout \
                 is decided at build time (wasmplc-core/spec/abi.md §5)"
            )))
        }
        Err(LiteralError::Uncaught(e)) => return Err(PyTasksError::Uncaught(e)),
    };
    let PyValue::Dict(items) = raw else {
        return Err(spec(format!(
            "{name}: RETAIN must be a dict of key -> type or (type, default)"
        )));
    };

    let mut out = Vec::new();
    for (key, spec_value) in items {
        let key = match key {
            PyValue::Str(k)
                if is_identifier(&k) && !matches!(k.as_str(), "io" | "retain" | "scan") =>
            {
                k
            }
            other => {
                return Err(spec(format!(
                    "{name}: RETAIN key {} is not a usable identifier",
                    other.repr()
                )))
            }
        };
        let (iec_type, default) = match spec_value {
            PyValue::Str(t) => (t, PyValue::None),
            PyValue::Tuple(pair) if pair.len() == 2 && matches!(pair[0], PyValue::Str(_)) => {
                let mut pair = pair.into_iter();
                let Some(PyValue::Str(t)) = pair.next() else {
                    unreachable!("checked")
                };
                (t, pair.next().unwrap_or(PyValue::None))
            }
            _ => {
                return Err(spec(format!(
                    "{name}: RETAIN[{}] must be a type name or (type, default)",
                    str_repr(&key)
                )))
            }
        };
        let Some((kind, _)) = kind_of(&iec_type) else {
            return Err(spec(format!(
                "{name}: RETAIN[{}]: unsupported IEC type {}",
                str_repr(&key),
                str_repr(&iec_type)
            )));
        };
        let float_kind = kind == "F32" || kind == "F64";
        let default = match default {
            PyValue::None if iec_type == "BOOL" => PyValue::Bool(false),
            PyValue::None if float_kind => PyValue::Float(0.0),
            PyValue::None => PyValue::Int(PyInt::from_i64(0)),
            other => other,
        };
        let accepted = match (&default, iec_type.as_str(), float_kind) {
            (PyValue::Bool(b), "BOOL", _) => Some(RetainDefault::Bool(*b)),
            (PyValue::Int(n), "BOOL", _) => Some(RetainDefault::Int(n.clone())),
            (PyValue::Int(n), _, _) => Some(RetainDefault::Int(n.clone())),
            (PyValue::Float(f), _, true) => Some(RetainDefault::Float(*f)),
            _ => None,
        };
        let Some(default_value) = accepted else {
            return Err(spec(format!(
                "{name}: RETAIN[{}] default {} does not \
                 fit IEC type {iec_type}",
                str_repr(&key),
                default.repr()
            )));
        };
        out.push(RetainDecl {
            key,
            iec_type,
            default: default_value,
        });
    }
    Ok(out)
}

/// A Python task of the project: the task that schedules it, its instance,
/// its interval and its file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PyTask {
    pub task: String,
    pub instance: String,
    pub interval_us: i64,
    pub file: PathBuf,
}

/// A RETAIN key as a field of the retain region.
#[derive(Clone, Debug, PartialEq)]
pub struct RetainField {
    /// Instance-scoped, uppercased: `CONFIG0.RES0.SUPER_INST.TOTAL`.
    pub path: String,
    /// `py<i>_<key>`.
    pub c_name: String,
    pub iec_type: String,
    pub key: String,
    pub default: RetainDefault,
}

/// Every task file's RETAIN keys as retain-region fields for
/// matiec_retain::generate_retain_bridge's extra fields: instance-scoped
/// paths (CONFIG0.RES0.SUPER_INST.TOTAL - so migration matches them like
/// any retained variable) and py-prefixed c_names (an ST VAR RETAIN of the
/// same name must not collide in retain_t). Key names must be unique
/// ACROSS the project's Python tasks: they share one `retain` namespace at
/// runtime (v0).
pub fn collect_retain_fields(
    py_tasks: &[PyTask],
    config_name: &str,
    resource_name: &str,
) -> Result<Vec<RetainField>, PyTasksError> {
    let mut fields = Vec::new();
    let mut seen: BTreeMap<String, String> = BTreeMap::new();
    for (i, t) in py_tasks.iter().enumerate() {
        for d in parse_retain_decl(&t.file)? {
            let lower = d.key.to_lowercase();
            if let Some(prior) = seen.get(&lower).filter(|p| !p.is_empty()) {
                return Err(spec(format!(
                    "RETAIN key {} declared by both {prior} and \
                     {} - keys share one namespace (v0)",
                    str_repr(&d.key),
                    file_name(&t.file)
                )));
            }
            seen.insert(lower.clone(), file_name(&t.file));
            fields.push(RetainField {
                path: format!("{config_name}.{resource_name}.{}.{}", t.instance, d.key)
                    .to_uppercase(),
                c_name: format!("py{i}_{lower}"),
                iec_type: d.iec_type,
                key: d.key,
                default: d.default,
            });
        }
    }
    Ok(fields)
}

// ---- the task model --------------------------------------------------------

/// `d[key]` of a dict the Python indexed.
fn item<'a>(d: &'a Value, key: &str) -> Result<&'a Value, PyTasksError> {
    d.get(key).ok_or_else(|| key_error(key))
}

/// A name the Python called `.lower()`/`.upper()` on: a text.
fn name_text<'a>(v: &'a Value, what: &str) -> Result<&'a str, PyTasksError> {
    v.as_str().ok_or_else(|| {
        PyTasksError::Uncaught(PythonException::new(
            "AttributeError",
            format!("{} has no attribute '{what}'", python_repr(v)),
        ))
    })
}

/// `int(v)` of a JSON value.
fn python_int(v: &Value) -> Result<i64, PyTasksError> {
    if let Some(n) = v.as_i64() {
        return Ok(n);
    }
    if let Some(f) = v.as_f64() {
        return Ok(f.trunc() as i64);
    }
    if let Some(b) = v.as_bool() {
        return Ok(b as i64);
    }
    if let Some(n) = v
        .as_str()
        .and_then(|s| s.trim().replace('_', "").parse().ok())
    {
        return Ok(n);
    }
    Err(PyTasksError::Uncaught(PythonException::new(
        "ValueError",
        format!("invalid literal for int() with base 10: {}", python_repr(v)),
    )))
}

fn list_of<'a>(model: &'a Value, key: &str) -> Vec<&'a Value> {
    model
        .get(key)
        .and_then(Value::as_array)
        .map(|a| a.iter().collect())
        .unwrap_or_default()
}

/// Splits the structured task model into the IEC part (handed to
/// generate_configuration and the compiler, unchanged in shape) and the
/// Python tasks (each bound to one .py file by instance `pou` == file stem,
/// case-insensitively - the same file-declares-the-POU rule the graphical
/// documents use). Returns (iec_model, py_tasks) with py_tasks in config
/// declaration order.
pub fn partition_config(
    config_model: &Value,
    py_files: &[PathBuf],
) -> Result<(Value, Vec<PyTask>), PyTasksError> {
    let mut stems: BTreeMap<String, &PathBuf> = BTreeMap::new();
    for f in py_files {
        let key = stem(f).to_lowercase();
        if stems.contains_key(&key) {
            return Err(spec(format!(
                "two Python task files share the name {}",
                str_repr(&stem(f))
            )));
        }
        stems.insert(key, f);
    }

    let mut model = config_model.clone();
    // Keyed by the value's repr: a dict's keys are values, and `'a'` and
    // `1` are different keys.
    let mut tasks_by_name: BTreeMap<String, &Value> = BTreeMap::new();
    for t in list_of(config_model, "tasks") {
        tasks_by_name.insert(python_repr(item(t, "name")?), t);
    }
    let instances = list_of(config_model, "instances");
    let mut is_python = Vec::with_capacity(instances.len());
    for i in &instances {
        let pou = match i.get("pou") {
            None => "",
            Some(v) => name_text(v, "lower")?,
        };
        is_python.push(stems.contains_key(&pou.to_lowercase()));
    }
    let py_instances: Vec<&Value> = instances
        .iter()
        .zip(&is_python)
        .filter(|(_, py)| **py)
        .map(|(i, _)| *i)
        .collect();
    let mut py_task_names: BTreeSet<String> = BTreeSet::new();
    for i in &py_instances {
        py_task_names.insert(python_repr(item(i, "task")?));
    }

    // A task either runs Python or runs IEC programs, never both: the
    // dispatch gate lives in different generated code for each, and a
    // shared task would run half its instances through the compiler and
    // half through the bridge - a scheduling surprise nobody asked for.
    for (inst, py) in instances.iter().zip(&is_python) {
        if !py
            && inst
                .get("task")
                .is_some_and(|t| py_task_names.contains(&python_repr(t)))
        {
            return Err(spec(format!(
                "task {} schedules both a Python file and the \
                 IEC program {} - give the Python task its own \
                 task entry",
                python_repr(item(inst, "task")?),
                python_repr(item(inst, "pou")?)
            )));
        }
    }
    let mut by_task: Vec<(String, usize)> = Vec::new();
    for inst in &py_instances {
        let name = python_repr(item(inst, "task")?);
        match by_task.iter_mut().find(|(n, _)| *n == name) {
            Some((_, count)) => *count += 1,
            None => by_task.push((name, 1)),
        }
    }
    for (task_name, count) in &by_task {
        if *count > 1 {
            return Err(spec(format!(
                "task {task_name} schedules {count} Python instances - \
                 one Python file per task (v0)"
            )));
        }
    }

    let mut py_tasks = Vec::new();
    for inst in &py_instances {
        let Some(t) = tasks_by_name.get(&python_repr(item(inst, "task")?)) else {
            return Err(spec(format!(
                "instance {} references unknown task {}",
                python_repr(item(inst, "name")?),
                python_repr(item(inst, "task")?)
            )));
        };
        let pou = name_text(item(inst, "pou")?, "lower")?.to_lowercase();
        py_tasks.push(PyTask {
            task: name_text(item(t, "name")?, "upper")?.to_owned(),
            instance: name_text(item(inst, "name")?, "upper")?.to_owned(),
            interval_us: python_int(item(t, "interval_us")?)?,
            file: stems[&pou].clone(),
        });
    }

    // A .py with no instance is simply NOT PART of this program - the same
    // standing an ST PROGRAM has when nothing instantiates it, and a state
    // the Workbench already shows as a "not scheduled" chip. It used to be
    // fatal here, which made an ordinary intermediate step (write the file,
    // schedule it next) break every build in the project until it was
    // scheduled. Excluded rather than refused; the build warns by name so a
    // MIS-scheduled file (instance pou typo) still says so out loud instead
    // of quietly never running.

    // The Python TASKS stay in the model: they are declared to the compiler
    // as programless TASK entries, which makes its own common-ticktime
    // computation (the GCD of every declared interval) the one time base
    // for IEC and Python alike - a Python task may be the fastest task, or
    // the only one. Only the INSTANCES are removed; matiec's grammar has no
    // notion of a Python program.
    let kept: Vec<Value> = instances
        .iter()
        .zip(&is_python)
        .filter(|(_, py)| !**py)
        .map(|(i, _)| (*i).clone())
        .collect();
    if let Some(m) = model.as_object_mut() {
        m.insert("instances".into(), Value::Array(kept));
    }
    for t in &py_tasks {
        for name in [&t.task, &t.instance] {
            if name.to_uppercase().starts_with("WASMPLC_PY_IDLE") {
                return Err(spec(format!(
                    "{} is a reserved name (the generated Python-only idle)",
                    str_repr(name)
                )));
            }
        }
    }
    Ok((model, py_tasks))
}

/// Freezes one task file to bytecode. -s keeps the ORIGINAL filename in
/// the bytecode, so a runtime traceback names the user's file.
pub fn run_mpy_cross(
    mpy_cross: &Path,
    py_file: &Path,
    out: &Path,
) -> Result<Vec<u8>, PyTasksError> {
    let name = file_name(py_file);
    let result = Command::new(mpy_cross)
        .arg("-s")
        .arg(&name)
        .arg("-o")
        .arg(out)
        .arg(py_file)
        .output()?;
    if !result.status.success() {
        // text=True, errors="replace": decoded, universal newlines.
        let text = |b: &[u8]| {
            String::from_utf8_lossy(b)
                .replace("\r\n", "\n")
                .replace('\r', "\n")
        };
        return Err(spec(format!(
            "mpy-cross failed on {name}:\n{}{}",
            text(&result.stdout),
            text(&result.stderr)
        )));
    }
    Ok(std::fs::read(out)?)
}

// ---- the bridge ------------------------------------------------------------

/// One `io.<TAG>` binding of the process image.
struct Binding {
    name: String,
    offset: String,
    bit: String,
    kind: &'static str,
    width: u8,
    writable: u8,
}

/// The io table: one entry per located symbol whose LAST path segment is
/// unique across the process image (the segment is the tag the user knows:
/// CONFIG0.START_BUTTON binds as io.START_BUTTON). Ambiguous names (two
/// instances of one POU type both declaring `motor`) are skipped and
/// reported, never guessed at.
fn bindings(
    pi_symbols: &[Map<String, Value>],
) -> Result<(Vec<Binding>, Vec<String>), PyTasksError> {
    let mut by_name: BTreeMap<String, Vec<&Map<String, Value>>> = BTreeMap::new();
    for s in pi_symbols {
        let path = s.get("path").ok_or_else(|| key_error("path"))?;
        let path = name_text(path, "rsplit")?;
        let name = path.rsplit('.').next().unwrap_or(path).to_owned();
        by_name.entry(name).or_default().push(s);
    }
    let python_str = |v: &Value| match v {
        Value::String(s) => s.clone(),
        other => python_repr(other),
    };
    let mut entries = Vec::new();
    let mut skipped = Vec::new();
    for (name, syms) in by_name {
        if syms.len() > 1 {
            skipped.push(name);
            continue;
        }
        let s = syms[0];
        let type_value = s.get("type").ok_or_else(|| key_error("type"))?;
        let Some((kind, width)) = type_value.as_str().and_then(kind_of) else {
            skipped.push(format!("{name} ({})", python_str(type_value)));
            continue;
        };
        let bit = if type_value.as_str() == Some("BOOL") {
            s.get("bit").map(python_str).unwrap_or_else(|| "-1".into())
        } else {
            "-1".into()
        };
        let input = s
            .get("flags")
            .ok_or_else(|| key_error("flags"))?
            .as_array()
            .is_some_and(|f| f.iter().any(|x| x.as_str() == Some("input")));
        entries.push(Binding {
            name: name.clone(),
            offset: python_str(s.get("offset").ok_or_else(|| key_error("offset"))?),
            bit,
            kind,
            width,
            writable: if input { 0 } else { 1 },
        });
    }
    Ok((entries, skipped))
}

fn c_bytes(name: &str, data: &[u8]) -> String {
    let mut lines = vec![format!("static const uint8_t {name}[] = {{")];
    for chunk in data.chunks(16) {
        let row: String = chunk.iter().map(|b| format!("0x{b:02x},")).collect();
        lines.push(format!("    {row}"));
    }
    lines.push("};".into());
    lines.join("\n")
}

/// One cold-default store into the retain region, emitted as C.
fn c_default(
    kind: &str,
    width: u8,
    offset: i64,
    default: &RetainDefault,
) -> Result<String, PyTasksError> {
    let overflow =
        |message: &str| PyTasksError::Uncaught(PythonException::new("OverflowError", message));
    if kind == "F32" || kind == "F64" {
        let ctype = if kind == "F32" { "float" } else { "double" };
        let value = match default {
            RetainDefault::Bool(b) => *b as i64 as f64,
            RetainDefault::Int(n) => n
                .to_f64()
                .ok_or_else(|| overflow("int too large to convert to float"))?,
            RetainDefault::Float(f) => *f,
        };
        return Ok(format!(
            "    {{ {ctype} v = {}; memcpy(ret + {offset}u, &v, {width}); }}",
            float_repr(value)
        ));
    }
    let value = match default {
        RetainDefault::Bool(b) => PyInt::from_i64(*b as i64),
        RetainDefault::Int(n) => n.clone(),
        RetainDefault::Float(f) if f.is_finite() => PyInt::from_float_exact(*f),
        RetainDefault::Float(f) => {
            return Err(overflow(if f.is_nan() {
                "cannot convert float NaN to integer"
            } else {
                "cannot convert float infinity to integer"
            }))
        }
    };
    Ok(format!(
        "    {{ long long v = {value}ll; memcpy(ret + {offset}u, &v, {width}); }}"
    ))
}

/// The generated idle PROGRAM a Python-only project carries: matiec's
/// grammar requires at least one PROGRAM per RESOURCE, and this is the
/// smallest one it accepts (a bare skeleton is rejected). Reserved name;
/// filtered out of tasks metadata, instrumentation and symbols, so it
/// never surfaces anywhere a user looks.
pub fn idle_pou_text() -> &'static str {
    concat!(
        "\nPROGRAM WASMPLC_PY_IDLE\n",
        "VAR\n",
        "    WASMPLC_PY_IDLE_NOP : SINT;\n",
        "END_VAR\n\n",
        "WASMPLC_PY_IDLE_NOP := 0;\n\n",
        "END_PROGRAM\n",
    )
}

/// A Python RETAIN key's place in the retain region, for the bridge.
#[derive(Clone, Debug, PartialEq)]
pub struct RetainBinding {
    pub key: String,
    pub iec_type: String,
    pub default: RetainDefault,
    pub offset: i64,
}

/// A library file and the module name `import` finds it by (its stem).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PyLib {
    pub module: String,
    pub file: PathBuf,
}

/// generate_py_bridge's keyword arguments.
#[derive(Clone, Debug)]
pub struct BridgeOptions<'a> {
    pub heap_kb: i64,
    pub retain_bindings: &'a [RetainBinding],
    /// Each Python task's divisor of the tick, by its task name uppercased
    /// (the compiler's gating assignments).
    pub gate_divisors: &'a BTreeMap<String, i64>,
    /// The library files, already in execution order (order_libraries).
    pub py_libs: &'a [PyLib],
    pub lib_blobs: &'a [Vec<u8>],
}

static NO_DIVISORS: BTreeMap<String, i64> = BTreeMap::new();

impl Default for BridgeOptions<'_> {
    fn default() -> Self {
        BridgeOptions {
            heap_kb: 48,
            retain_bindings: &[],
            gate_divisors: &NO_DIVISORS,
            py_libs: &[],
            lib_blobs: &[],
        }
    }
}

/// A Python task as `wasmplc.tasks` has it, after the IEC tasks'.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PyTaskMeta {
    pub name: String,
    pub interval_us: i64,
    pub divisor: i64,
}

/// Writes gen_dir/{py_layout.h, py_bridge.c}. Returns (metadata for
/// wasmplc.tasks - name/interval_us/divisor, appended after the IEC tasks'
/// - and the list of skipped ambiguous binding names for a build warning).
///
/// `options.py_libs` are the project's LIBRARY files (no `scan()`),
/// already in execution order (order_libraries): each becomes a module
/// registered in `sys.modules` before any task module body runs.
pub fn generate_py_bridge(
    gen_dir: &Path,
    py_tasks: &[PyTask],
    mpy_blobs: &[Vec<u8>],
    pi_symbols: &[Map<String, Value>],
    common_ticktime_us: i64,
    n_iec_tasks: usize,
    options: &BridgeOptions,
) -> Result<(Vec<PyTaskMeta>, Vec<String>), PyTasksError> {
    // Divisors come from the compiler's OWN gating assignments (the Python
    // tasks are declared to it as programless TASKs), so any interval
    // combination it accepts is schedulable and Python may be the fastest
    // task in the project. The arithmetic check below is a belt: our
    // metadata and the compiler's tick must describe the same period.
    let mut divisors = Vec::new();
    for t in py_tasks {
        let Some(&d) = options.gate_divisors.get(&t.task.to_uppercase()) else {
            return Err(spec(format!(
                "Python task {} has no gating assignment in \
                 matiec's output - was it declared in the CONFIGURATION?",
                str_repr(&t.task)
            )));
        };
        if d * common_ticktime_us != t.interval_us {
            return Err(spec(format!(
                "Python task {}: matiec's divisor {d} x \
                 {common_ticktime_us} us tick != declared {} us",
                str_repr(&t.task),
                t.interval_us
            )));
        }
        divisors.push(d);
    }

    let (entries, skipped) = bindings(pi_symbols)?;
    let py_libs = options.py_libs;

    std::fs::write(
        gen_dir.join("py_layout.h"),
        format!(
            "/* py_layout.h - GENERATED by toolchain/py_tasks.py. Do not edit. */\n\
             #ifndef WASMPLC_PY_LAYOUT_H\n\
             #define WASMPLC_PY_LAYOUT_H\n\
             #define WASMPLC_PY_TASK_COUNT {}\n\
             #define WASMPLC_PY_LIB_COUNT {}\n\
             #define WASMPLC_PY_FILE_COUNT {}\n\
             #define WASMPLC_PY_FIRST_INDEX {n_iec_tasks}\n\
             #define WASMPLC_PY_HEAP_KB {}\n\
             #endif\n",
            py_tasks.len(),
            py_libs.len(),
            // Debugger file indices span both: a library is ordinary source
            // and gets breakpoints like any other file (spec/libraries.md D4).
            py_tasks.len() + py_libs.len(),
            options.heap_kb
        ),
    )?;

    let blob_defs = mpy_blobs
        .iter()
        .enumerate()
        .map(|(i, blob)| c_bytes(&format!("PY_MPY_{i}"), blob))
        .collect::<Vec<_>>()
        .join("\n");
    let lib_blob_defs = options
        .lib_blobs
        .iter()
        .enumerate()
        .map(|(i, blob)| c_bytes(&format!("PY_LIB_MPY_{i}"), blob))
        .collect::<Vec<_>>()
        .join("\n");
    // A sentinel row keeps the initializer legal for a project with no
    // libraries; WASMPLC_PY_LIB_COUNT is the literal truth, so nothing ever
    // reads it (the same shape the binding tables use).
    let lib_rows = or_sentinel(
        py_libs
            .iter()
            .enumerate()
            .map(|(i, lib)| {
                format!(
                    "    {{ \"{}\", \"{}\", PY_LIB_MPY_{i}, sizeof(PY_LIB_MPY_{i}) }},",
                    lib.module,
                    file_name(&lib.file)
                )
            })
            .collect(),
        "    { \"\", \"\", NULL, 0 },",
    );
    // A sentinel row keeps the initializer non-empty when a project has no
    // located variables at all; PI_BINDING_COUNT is the literal truth.
    let binding_rows = or_sentinel(
        entries
            .iter()
            .map(|e| {
                format!(
                    "    {{ \"{}\", {}u, {}, PK_{}, {}, {} }},",
                    e.name, e.offset, e.bit, e.kind, e.width, e.writable
                )
            })
            .collect(),
        "    { \"\", 0u, -1, PK_BOOL, 1, 0 },",
    );
    let n_bindings = entries.len();

    let mut ret_entries = Vec::new();
    for r in options.retain_bindings {
        let (kind, width) = kind_of(&r.iec_type).ok_or_else(|| key_error(&r.iec_type))?;
        ret_entries.push((r, kind, width));
    }
    let ret_rows = or_sentinel(
        ret_entries
            .iter()
            .map(|(r, kind, width)| {
                format!(
                    "    {{ \"{}\", {}u, -1, PK_{kind}, {width}, 1 }},",
                    r.key, r.offset
                )
            })
            .collect(),
        "    { \"\", 0u, -1, PK_BOOL, 1, 0 },",
    );
    let n_ret = ret_entries.len();
    let mut cold = Vec::new();
    for (r, kind, width) in &ret_entries {
        cold.push(c_default(kind, *width, r.offset, &r.default)?);
    }
    let cold_inits = or_sentinel(cold, "    (void)ret;");
    let task_rows = py_tasks
        .iter()
        .zip(&divisors)
        .enumerate()
        .map(|(i, (t, d))| {
            format!(
                "    {{ \"{}\", \"{}\", {d}u, PY_MPY_{i}, sizeof(PY_MPY_{i}) }},",
                t.task,
                file_name(&t.file)
            )
        })
        .collect::<Vec<_>>()
        .join("\n");

    let n_bindings = n_bindings.to_string();
    let n_ret = n_ret.to_string();
    let bridge = fill_template(
        BRIDGE_TEMPLATE,
        &[
            ("blob_defs", &blob_defs),
            ("lib_blob_defs", &lib_blob_defs),
            ("task_rows", &task_rows),
            ("lib_rows", &lib_rows),
            ("binding_rows", &binding_rows),
            ("n_bindings", &n_bindings),
            ("ret_rows", &ret_rows),
            ("n_ret", &n_ret),
            ("cold_inits", &cold_inits),
        ],
    );
    std::fs::write(gen_dir.join("py_bridge.c"), bridge)?;

    let meta = py_tasks
        .iter()
        .zip(&divisors)
        .map(|(t, d)| PyTaskMeta {
            name: t.task.clone(),
            interval_us: t.interval_us,
            divisor: *d,
        })
        .collect();
    Ok((meta, skipped))
}

/// `"\n".join(rows) or sentinel`.
fn or_sentinel(rows: Vec<String>, sentinel: &str) -> String {
    if rows.is_empty() {
        sentinel.to_owned()
    } else {
        rows.join("\n")
    }
}

/// The f-string's fields filled in, in one pass: a value holding a field's
/// name is written as it is.
fn fill_template(template: &str, fields: &[(&str, &str)]) -> String {
    let mut out =
        String::with_capacity(template.len() + fields.iter().map(|(_, v)| v.len()).sum::<usize>());
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let field = fields
            .iter()
            .find(|(name, _)| after.starts_with(name) && after[name.len()..].starts_with('}'));
        match field {
            Some((name, value)) => {
                out.push_str(value);
                rest = &after[name.len() + 1..];
            }
            None => {
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// py_bridge.c, the Python's f-string with its `{{`/`}}` written as the
/// braces they are and its fields as `{name}` (the only `{identifier}`
/// spans in it).
const BRIDGE_TEMPLATE: &str = r#"/* py_bridge.c - GENERATED by toolchain/py_tasks.py. Do not edit.
 *
 * The MicroPython half of a mixed module. Every body that can execute
 * Python is entered through wasmplc_drive() (wasmplc-toolchain/wasmplc-build/mpy/eh/setjmp.h;
 * the name is the Asyncify runtime's, used until 2026-12-20): it runs the
 * body, then any collection deferred while Python ran, so a collection
 * never meets a live Python frame.
 */
#include <stdint.h>
#include <string.h>
#include <strings.h>   /* strcasecmp - the IEC case-insensitive fallback */
#include "port/micropython_embed.h"
#include "py/runtime.h"
#include "py/objmodule.h"   /* mp_obj_module_get_globals - library modules */
#include "py/gc.h"
#include "py/stackctrl.h"
#include "py/persistentcode.h"
#include "py/mphal.h"
#include "setjmp.h"

/* MicroPython's C recursion limit, short of the wasm stack: past it a
 * program gets a catchable RuntimeError, not a stack overflow. The build
 * always sets it: 24 KB of the 32 KB stack (wasm_eh.rs). The default
 * here is from the 256 KB stack Asyncify needed (until 2026-12-20). */
#ifndef WASMPLC_PY_STACK_LIMIT
#define WASMPLC_PY_STACK_LIMIT (232 * 1024)
#endif
#include "py_layout.h"

extern unsigned int wasmplc_current_task;   /* wasmplc-toolchain/wasmplc-build/matiec_glue.c */
extern unsigned int wasmplc_task_ran_mask;
extern unsigned int wasmplc_task_runs;
extern uint32_t pi_offset(void);           /* the packed process image */
extern uint32_t retain_offset(void);       /* the retain region (RET) */

/* THE HEAP IS NOT AN ARRAY (2026-12-21): it starts where the module's
 * static memory ends, the linker's __heap_base, and has `bytes` bytes -
 * words a deploy can set without rebuilding, read through the
 * exported function below (wasmplc-toolchain/modkit/src/py_heap.rs). The
 * build sets the exported __heap_base global and the memory's pages to
 * the heap's end; the engineering server sets the three again to what a
 * controller's pool leaves. Volatile: a constant the compiler folded
 * into the code would be one no deploy could change. Never sized from
 * memory.size - WAMR's shrunk memory says 1 page for a module this
 * small. Nothing else allocates above __heap_base: no Python build links
 * malloc, and the debugger's snapshot grows the memory past its end. */
extern unsigned char __heap_base;
static volatile uint32_t py_heap_words[3] = {
    (uint32_t)(uintptr_t)&__heap_base, WASMPLC_PY_HEAP_KB * 1024u,
    /* MicroPython's recursion limit, likewise: lowered at deploy to what
     * the controller's stack holds (server/src/python_heap.rs), so a program recursing without end gets
     * a RuntimeError it can catch before the stack faults. */
    WASMPLC_PY_STACK_LIMIT};

/* Its whole body is the words' address: what py_heap.rs reads. */
__attribute__((export_name("wasmplc_py_heap"), visibility("default")))
uint32_t wasmplc_py_heap(void) {
    return (uint32_t)(uintptr_t)py_heap_words;
}
static int py_faulted;
/* Each task's scan(), as init found it. The collector does not scan C
 * statics, so init also stores them, as a tuple, in __main__'s globals
 * (a root): a task whose scan() rebinds its own name (`global scan;
 * scan = other`) must not leave a pointer to a freed function here. */
static mp_obj_t py_scan_fn[WASMPLC_PY_TASK_COUNT];
/* Each task module's globals dict, mirrored for the globals export
 * below. GC-safe without registration: the same dicts are stored in
 * __main__'s globals (a GC root) at init. */
static mp_obj_t py_task_dict[WASMPLC_PY_TASK_COUNT];

/* ---- frozen bytecode (mpy-cross, one blob per .py file) ---- */
{blob_defs}
{lib_blob_defs}

typedef struct {
    const char *task_name;
    const char *file_name;   /* the user's .py file - what a traceback and
                              * a debugger breakpoint both name */
    uint32_t divisor;        /* of matiec's common ticktime */
    const uint8_t *mpy;
    uint32_t mpy_len;
} py_task_t;
static const py_task_t PY_TASKS[WASMPLC_PY_TASK_COUNT] = {
{task_rows}
};

/* ---- library files: a `.py` with no scan() (spec/libraries.md §4b) ----
 * Not scheduled by anything - these are modules the task files import.
 * The order is the BUILD's (order_libraries): a module must be in
 * sys.modules before another module's body imports it, and there is no
 * filesystem here to fall back on when it is not. */
typedef struct {
    const char *module_name;  /* the file stem - what `import <name>` says */
    const char *file_name;    /* the user's .py - traceback and breakpoints */
    const uint8_t *mpy;
    uint32_t mpy_len;
} py_lib_t;
static const py_lib_t PY_LIBS[WASMPLC_PY_LIB_COUNT > 0 ? WASMPLC_PY_LIB_COUNT : 1] = {
{lib_rows}
};
/* Each library module's globals, for the live listing below. GC-safe
 * without registration: the modules are in sys.modules, a GC root. */
static mp_obj_t py_lib_dict[WASMPLC_PY_LIB_COUNT > 0 ? WASMPLC_PY_LIB_COUNT : 1];

/* ---- io: the process-image binding ------------------------------------
 * One entry per located symbol with an unambiguous tag. Reads and writes
 * go straight to the packed image bytes (wasmplc-core/spec/abi.md §2a): the image is
 * authoritative between ST executions, ST's copy-in picks up foreign
 * writes next scan, and its diff-based copy-out only writes bytes the ST
 * scan itself changed - so a Python-owned output survives, exactly like
 * a host write. Same thread, sequential within scan(): no locking. */
enum { PK_BOOL, PK_I, PK_U, PK_F32, PK_F64 };
typedef struct {
    const char *name;
    uint32_t offset;
    int8_t bit;              /* packed BOOL bit 0-7; -1 = whole byte
                              * (retain/aux BOOLs are u8, wasmplc-core/spec/abi.md §6) */
    uint8_t kind;
    uint8_t width;
    uint8_t writable;        /* 0 for inputs - the driver owns them */
} pi_binding_t;
static const pi_binding_t PI_BINDINGS[] = {
{binding_rows}
};
#define PI_BINDING_COUNT {n_bindings}u
static qstr pi_qstr[PI_BINDING_COUNT + 1u];

/* The Python RETAIN keys (wasmplc-core/spec/abi.md §5, spec/languages.md §4): laid
 * out INSIDE retain_t after the ST fields by the same layout pass, so
 * path+type migration carries them across an online change like any
 * retained variable. Reads and writes go straight to the region
 * (write-through), which is why retain_bridge.c's backup/restore never
 * copy them - there is nothing else they could be copied from. */
static const pi_binding_t RETAIN_BINDINGS[] = {
{ret_rows}
};
#define RETAIN_BINDING_COUNT {n_ret}u
static qstr retain_qstr[RETAIN_BINDING_COUNT + 1u];

static uint8_t *pi_base(void) { return (uint8_t *)(uintptr_t)pi_offset(); }
static uint8_t *ret_base(void) { return (uint8_t *)(uintptr_t)retain_offset(); }

static mp_obj_t pi_load(uint8_t *base, const pi_binding_t *b) {
    const uint8_t *p = base + b->offset;
    if (b->kind == PK_BOOL) {
        if (b->bit < 0) {
            return mp_obj_new_bool(p[0] != 0);
        }
        return mp_obj_new_bool((p[0] >> b->bit) & 1u);
    }
    if (b->kind == PK_F32) {
        float f;
        memcpy(&f, p, 4);
        return mp_obj_new_float((mp_float_t)f);
    }
    if (b->kind == PK_F64) {
        double d;
        memcpy(&d, p, 8);
        return mp_obj_new_float((mp_float_t)d);
    }
    uint64_t raw = 0;                      /* LE, same as the image */
    memcpy(&raw, p, b->width);
    if (b->kind == PK_I) {
        int shift = 64 - 8 * b->width;
        return mp_obj_new_int_from_ll(((int64_t)(raw << shift)) >> shift);
    }
    return mp_obj_new_int_from_ull(raw);
}

static void pi_store(uint8_t *base, const pi_binding_t *b, mp_obj_t v) {
    if (!b->writable) {
        mp_raise_TypeError(MP_ERROR_TEXT("input channel is read-only"));
    }
    uint8_t *p = base + b->offset;
    if (b->kind == PK_BOOL) {
        if (b->bit < 0) {
            p[0] = mp_obj_is_true(v) ? 1 : 0;
            return;
        }
        uint8_t mask = (uint8_t)(1u << b->bit);
        if (mp_obj_is_true(v)) {
            p[0] |= mask;
        } else {
            p[0] &= (uint8_t)~mask;
        }
        return;
    }
    if (b->kind == PK_F32) {
        float f = (float)mp_obj_get_float(v);
        memcpy(p, &f, 4);
        return;
    }
    if (b->kind == PK_F64) {
        double d = (double)mp_obj_get_float(v);
        memcpy(p, &d, 8);
        return;
    }
    long long ll = mp_obj_get_ll(v);       /* small ints AND mpz, full 64 */
    memcpy(p, &ll, b->width);
}

static int binding_find(const pi_binding_t *table, const qstr *qstrs,
                        size_t count, qstr attr) {
    /* Interned-qstr compare first: the exact spelling costs no string
     * walk on the scan path. */
    for (size_t i = 0; i < count; i++) {
        if (qstrs[i] == attr) {
            return (int)i;
        }
    }
    /* The names behind io./retain. are IEC identifiers, and IEC
     * identifiers are CASE-INSENSITIVE - matiec canonicalizes them
     * uppercase, but a user who tagged a channel `lamp` must be able to
     * write io.lamp (Python's attr access is case-sensitive; the IEC
     * name it reaches is not). Small table, strcasecmp fallback. */
    const char *want = qstr_str(attr);
    for (size_t i = 0; i < count; i++) {
        if (strcasecmp(table[i].name, want) == 0) {
            return (int)i;
        }
    }
    return -1;
}

static void binding_attr(const pi_binding_t *table, const qstr *qstrs,
                         size_t count, uint8_t *base, qstr attr,
                         mp_obj_t *dest) {
    int i = binding_find(table, qstrs, count, attr);
    if (i >= 0) {
        const pi_binding_t *b = &table[i];
        if (dest[0] == MP_OBJ_NULL) {
            dest[0] = pi_load(base, b);           /* load */
        } else if (dest[0] == MP_OBJ_SENTINEL && dest[1] != MP_OBJ_NULL) {
            pi_store(base, b, dest[1]);           /* store */
            dest[0] = MP_OBJ_NULL;
        }
        return;
    }
    /* unknown attr: leave dest untouched -> AttributeError, which names
     * the missing tag - a typo should read as one */
}

static void io_attr(mp_obj_t self_in, qstr attr, mp_obj_t *dest) {
    (void)self_in;
    binding_attr(PI_BINDINGS, pi_qstr, PI_BINDING_COUNT, pi_base(), attr, dest);
}

static void retain_attr(mp_obj_t self_in, qstr attr, mp_obj_t *dest) {
    (void)self_in;
    binding_attr(RETAIN_BINDINGS, retain_qstr, RETAIN_BINDING_COUNT,
                 ret_base(), attr, dest);
}

static MP_DEFINE_CONST_OBJ_TYPE(io_type, MP_QSTR_object, MP_TYPE_FLAG_NONE,
    attr, io_attr);
static const mp_obj_base_t io_obj = { &io_type };
static MP_DEFINE_CONST_OBJ_TYPE(retain_type, MP_QSTR_object, MP_TYPE_FLAG_NONE,
    attr, retain_attr);
static const mp_obj_base_t retain_obj = { &retain_type };

/* Cold defaults for the RETAIN keys, called by the glue's init() when
 * the region's magic word is ABSENT - a cold start, a cold reset, or
 * the cold-init half of the scan engine's migration flow (wasmplc-core/spec/abi.md §5:
 * cold init, backup, overlay carried bytes, restore - which is exactly
 * what makes an ADDED key arrive at its declared default). Plain C, no
 * VM: it runs before wasmplc_py_init. */
void wasmplc_py_retain_cold_init(void) {
    uint8_t *ret = ret_base();
{cold_inits}
}

#if WASMPLC_PY_DEBUG
/* ---- statement-level stepping (debug builds only, spec/debugging.md
 * §2b) ------------------------------------------------------------------
 * The VM's settrace hooks (debug embed tree) call trace_cb per line;
 * a hit breakpoint or an armed step mode records the position in
 * dbg_ctl and stops the run via wasmplc_pause() - a longjmp out of the
 * run, which a resume replays from a snapshot up to the stop
 * (mpy/eh/wasm_eh_setjmp.c, PYTHON.md §10a). The host reads
 * dbg_ctl/enumerates globals while the stop stands and continues via
 * wasmplc_dbg_resume(). No collection runs while a stop stands: its
 * drive depth is left raised (wasm_eh_setjmp.c). */
#include "py/profile.h"
#include "py/objfun.h"

/* The module's one control block (wasmplc_dbg.h), here whatever else
 * stops in the module: a glue whose own statements stop too
 * (WASMPLC_ST_DEBUG) tests and writes this one, its files' indices after
 * the Python files'. */
#include "wasmplc_dbg.h"
volatile wasmplc_dbg_ctl_t wasmplc_dbg_ctl;
#define dbg_ctl wasmplc_dbg_ctl

__attribute__((export_name("wasmplc_dbg_ctl_offset"), visibility("default")))
uint32_t wasmplc_dbg_ctl_offset(void) { return (uint32_t)(uintptr_t)&dbg_ctl; }

MP_DECLARE_CONST_FUN_OBJ_3(trace_cb_obj);
static qstr py_file_qstr[WASMPLC_PY_FILE_COUNT];
static mp_obj_frame_t *dbg_paused_frame;
/* The paused frame's module globals, taken at the stop: what the listing
 * shows. (The replay debugger's stop leaves no frames behind - the frame's
 * code_state was on the C stack - so the listing must not go through
 * the frame.) */
static mp_obj_dict_t *dbg_paused_globals;
static int dbg_tick_pending;            /* a tick's python half is interrupted */
static unsigned long dbg_tick_tick;     /* which tick */
static uint32_t dbg_tick_next;          /* first task index still to run in it */
static int dbg_tick_done;               /* that tick completed via resume */
static unsigned long dbg_tick_done_tick;
#endif

/* ---- lifecycle (all bodies run under wasmplc_drive) ---- */

extern void wasmplc_hal_log_reset(void);

static void py_fault(mp_obj_t exc) {
    /* Reset first: the ring then carries exactly THIS fault's traceback,
     * which is the contract the scan engine's fault surfacing reads it under. */
    wasmplc_hal_log_reset();
    mp_hal_stdout_tx_strn_cooked("PY FAULT: ", 10);
    mp_obj_print_exception(&mp_plat_print, exc);
    py_faulted = 1;
}

static void *py_stack_top;

static void py_init_body(void) {
    /* The recorded stack top must sit at (or above) the SHALLOWEST frame
     * any later Python execution starts from, or mp_cstack_usage's
     * unsigned subtraction wraps and the stack check reads a one-frame
     * scan as infinite recursion. py_init_body's own frame is NOT that:
     * py_scan_body can legitimately run a few bytes shallower (the two
     * entry paths have different frame stacks - it missed by 16 bytes).
     * wasmplc_py_init records its own frame, one level below the init
     * export, which every scan-path body is strictly deeper than. */
    mp_embed_init((void *)(uintptr_t)py_heap_words[0], py_heap_words[1], py_stack_top);
    mp_stack_set_limit(py_heap_words[2]);
    for (size_t i = 0; i < PI_BINDING_COUNT; i++) {
        pi_qstr[i] = qstr_from_str(PI_BINDINGS[i].name);
    }
    for (size_t i = 0; i < RETAIN_BINDING_COUNT; i++) {
        retain_qstr[i] = qstr_from_str(RETAIN_BINDINGS[i].name);
    }
    /* LIBRARIES FIRST, in the build's order. Each becomes a real module
     * registered in sys.modules (mp_obj_new_module does the registering),
     * which is the whole mechanism: `import scale` in a task file finds a
     * loaded module or nothing at all - there is no filesystem here to
     * search, and no path to configure.
     *
     * A failure in a library body is a LOAD failure (spec/libraries.md
     * D3): py_fault poisons the VM with the traceback and the program
     * never runs, rather than faulting the first scan of whichever task
     * happened to touch it. */
    for (uint32_t l = 0; l < WASMPLC_PY_LIB_COUNT; l++) {
        nlr_buf_t nlr;
        if (nlr_push(&nlr) != 0) {
            py_fault(MP_OBJ_FROM_PTR(nlr.ret_val));
            return;
        }
        mp_obj_t mod = mp_obj_new_module(qstr_from_str(PY_LIBS[l].module_name));
        mp_obj_dict_t *globals = mp_obj_module_get_globals(mod);
        /* `io` is the DEVICE's process image, not one task's, so a
         * library gets it (D1). `retain` is instance-scoped and a library
         * has no instance, so it does not exist here - refused at build
         * (check_library_contract) rather than left to raise NameError. */
        mp_obj_dict_store(MP_OBJ_FROM_PTR(globals),
                          MP_OBJ_NEW_QSTR(qstr_from_str("io")),
                          MP_OBJ_FROM_PTR(&io_obj));
        mp_module_context_t *ctx = m_new_obj(mp_module_context_t);
        ctx->module.globals = globals;
        mp_compiled_module_t cm;
        cm.context = ctx;
        mp_raw_code_load_mem(PY_LIBS[l].mpy, PY_LIBS[l].mpy_len, &cm);
        mp_obj_t f = mp_make_function_from_proto_fun(cm.rc, ctx, MP_OBJ_NULL);
        mp_obj_dict_t *old_locals = mp_locals_get();
        mp_locals_set(globals);   /* module-level STORE_NAME goes through
                                   * LOCALS - see the task loop below */
        mp_call_function_0(f);
        mp_locals_set(old_locals);
        py_lib_dict[l] = MP_OBJ_FROM_PTR(globals);
        nlr_pop();
    }
    for (uint32_t t = 0; t < WASMPLC_PY_TASK_COUNT; t++) {
        nlr_buf_t nlr;
        if (nlr_push(&nlr) != 0) {
            py_fault(MP_OBJ_FROM_PTR(nlr.ret_val));
            return;
        }
        /* Each task file gets its own globals dict, stored into
         * __main__'s globals under the task name - __main__ is a GC
         * root, so the dict (and through it the loaded code and the
         * scan function) stays alive; a bare C static would not be
         * scanned by the collector. */
        mp_obj_t dict = mp_obj_new_dict(8);
        mp_obj_dict_store(MP_OBJ_FROM_PTR(mp_globals_get()),
                          MP_OBJ_NEW_QSTR(qstr_from_str(PY_TASKS[t].task_name)), dict);
        mp_obj_dict_store(dict, MP_OBJ_NEW_QSTR(qstr_from_str("io")),
                          MP_OBJ_FROM_PTR(&io_obj));
        mp_obj_dict_store(dict, MP_OBJ_NEW_QSTR(qstr_from_str("retain")),
                          MP_OBJ_FROM_PTR(&retain_obj));
        /* The exec_mpy shape from ports/embed/port/embed_util.c, with
         * OUR globals and OUR fault handling (a load/exec failure must
         * fault the program, not print-and-continue). */
        mp_module_context_t *ctx = m_new_obj(mp_module_context_t);
        ctx->module.globals = MP_OBJ_TO_PTR(dict);
        mp_compiled_module_t cm;
        cm.context = ctx;
        mp_raw_code_load_mem(PY_TASKS[t].mpy, PY_TASKS[t].mpy_len, &cm);
        mp_obj_t f = mp_make_function_from_proto_fun(cm.rc, ctx, MP_OBJ_NULL);
        /* Executing the module body: fun_bc_call switches GLOBALS to the
         * context's dict, but module-level STORE_NAME writes through
         * LOCALS, which nothing switches - without this swap every
         * task's `def scan` would land in __main__, defeating the
         * per-task namespace (found the hard way: KeyError: scan). */
        mp_obj_dict_t *old_locals = mp_locals_get();
        mp_locals_set(MP_OBJ_TO_PTR(dict));
        mp_call_function_0(f);
        mp_locals_set(old_locals);
        py_scan_fn[t] = mp_obj_dict_get(dict, MP_OBJ_NEW_QSTR(qstr_from_str("scan")));
        py_task_dict[t] = dict;
        nlr_pop();
    }
    {
        /* Roots py_scan_fn (see its declaration). Not a fault point: a
         * tuple of a few words, allocated right after the modules ran. */
        nlr_buf_t nlr;
        if (nlr_push(&nlr) != 0) {
            py_fault(MP_OBJ_FROM_PTR(nlr.ret_val));
            return;
        }
        mp_obj_dict_store(MP_OBJ_FROM_PTR(mp_globals_get()),
                          MP_OBJ_NEW_QSTR(qstr_from_str("__wasmplc_scan__")),
                          mp_obj_new_tuple(WASMPLC_PY_TASK_COUNT, py_scan_fn));
        nlr_pop();
    }
#if WASMPLC_PY_DEBUG
    /* Installed AFTER the module bodies ran: init is never traced, the
     * per-scan bodies are. */
    for (uint32_t t = 0; t < WASMPLC_PY_TASK_COUNT; t++) {
        py_file_qstr[t] = qstr_from_str(PY_TASKS[t].file_name);
    }
    /* Libraries are ordinary source and take breakpoints like any file
     * (spec/libraries.md D4) - the indices continue after the tasks', and
     * build.py writes wasmplc.debug's `files` list in the same order. */
    for (uint32_t l = 0; l < WASMPLC_PY_LIB_COUNT; l++) {
        py_file_qstr[WASMPLC_PY_TASK_COUNT + l] = qstr_from_str(PY_LIBS[l].file_name);
    }
    mp_prof_settrace(MP_OBJ_FROM_PTR(&trace_cb_obj));
#endif
}

static uint32_t py_run_idx;

static void py_scan_body(void) {
    nlr_buf_t nlr;
    if (nlr_push(&nlr) != 0) {
        py_fault(MP_OBJ_FROM_PTR(nlr.ret_val));
        return;
    }
    mp_call_function_0(py_scan_fn[py_run_idx]);
    nlr_pop();
}

/* ---- entry points called by matiec_glue.c (each enters Python through
 * the drive) ---- */

void wasmplc_py_init(void) {
#if WASMPLC_PY_DEBUG && defined(WASMPLC_DBG_REPLAY)
    /* Written after a stop, read by the resume: a replay debugger's
     * restore must not turn them back (mpy/eh/wasm_eh_setjmp.c). */
    {
        extern void wasmplc_hal_log_keep(void);
        wasmplc_hal_log_keep();
        wasmplc_replay_keep(&dbg_tick_pending, sizeof(dbg_tick_pending));
        wasmplc_replay_keep(&dbg_tick_tick, sizeof(dbg_tick_tick));
        wasmplc_replay_keep(&dbg_tick_next, sizeof(dbg_tick_next));
        wasmplc_replay_keep(&dbg_tick_done, sizeof(dbg_tick_done));
        wasmplc_replay_keep(&dbg_tick_done_tick, sizeof(dbg_tick_done_tick));
    }
#endif
    py_faulted = 0;
    py_stack_top = __builtin_frame_address(0);
    wasmplc_drive(py_init_body);
}

int wasmplc_py_faulted(void) {
    return py_faulted;
}

static void py_dispatch(uint32_t i) {
    if (py_faulted) {
        return;  /* poisoned; the glue traps at scan end */
    }
    wasmplc_current_task = WASMPLC_PY_FIRST_INDEX + i + 1u;
    wasmplc_task_ran_mask |= 1u << (WASMPLC_PY_FIRST_INDEX + i);
    wasmplc_task_runs++;
    py_run_idx = i;
    wasmplc_drive(py_scan_body);
    wasmplc_current_task = 0;
}

void wasmplc_py_tick(unsigned long tick) {
    uint32_t start = 0;
#if WASMPLC_PY_DEBUG
    if (dbg_tick_pending && tick == dbg_tick_tick) {
        start = dbg_tick_next;   /* resuming an interrupted tick */
    }
#endif
    for (uint32_t i = start; i < WASMPLC_PY_TASK_COUNT; i++) {
        if (tick % PY_TASKS[i].divisor == 0u) {
            py_dispatch(i);
#if WASMPLC_PY_DEBUG
            if (wasmplc_paused()) {
                /* Stopped inside task i's body. The body completes via
                 * wasmplc_dbg_resume (never a re-dispatch), so the tick
                 * continues at i+1 afterwards. */
                dbg_tick_pending = 1;
                dbg_tick_tick = tick;
                dbg_tick_next = i + 1u;
                return;
            }
#endif
        }
    }
#if WASMPLC_PY_DEBUG
    dbg_tick_pending = 0;
#endif
}

/* ---- module globals, enumerated for a live view -----------------------
 * `file.py:name=repr` lines into a linear-memory buffer - the log-ring
 * read-at-offset pattern. Module globals live in the VM heap (no fixed
 * offset, no declared type), so they can never be symbols; this export
 * is how a host shows them live anyway - the in-browser simulator at its
 * publish cadence, and the scan engine's `py_globals` op on a real device.
 *
 * The cost is bounded, because it is paid on the scan thread: the host
 * calls this under its process-image lock, so a scan can wait on it.
 * Measured on a Pi 4B (PREEMPT_RT, isolated core, AOT): 12 us for a
 * 9-name module, 33 us for 104 names, 54 us worst observed - no
 * measurable effect on scan max or overruns even at a 100 us period.
 * What makes that bound hold is the early-out below: the reprs ALLOCATE
 * in the VM heap and run guest code, so without a stop condition one
 * `history = [...10k items]` would make an unbounded listing (and the GC
 * churn to match) out of a read that is supposed to be cheap. */
#define PY_GLOBALS_CAP 4096u
static char py_globals_buf[PY_GLOBALS_CAP];
static uint32_t py_globals_len;

__attribute__((export_name("wasmplc_py_globals_offset"), visibility("default")))
uint32_t wasmplc_py_globals_offset(void) { return (uint32_t)(uintptr_t)py_globals_buf; }

/* Full buffer STOPS the enumeration rather than dropping bytes on the
 * floor: raising here unwinds out of mp_obj_print_helper into the nlr
 * landing pad in py_globals_body, which is the same path a repr that
 * raises on its own already takes. That is what bounds a single
 * pathological value - breaking between names (below) cannot, since the
 * cost is inside one repr. */
static void py_globals_print(void *env, const char *str, size_t len) {
    (void)env;
    for (size_t i = 0; i < len; i++) {
        if (py_globals_len >= PY_GLOBALS_CAP) {
            nlr_raise(mp_obj_new_exception_msg(&mp_type_MemoryError,
                                               MP_ERROR_TEXT("globals listing full")));
        }
        py_globals_buf[py_globals_len++] = str[i];
    }
}

static void py_globals_body(void) {
    py_globals_len = 0;
    nlr_buf_t nlr;
    if (nlr_push(&nlr) != 0) {
        /* A repr raised, or the buffer filled: whatever landed in the
         * buffer stands as a truncated listing, never a fault.
         *
         * The CONTRACT with the host (wasmplc-runtime-linux/spec/scan-engine-protocol.md): a
         * returned length of exactly PY_GLOBALS_CAP means truncated, and
         * the final line is then a PARTIAL repr - `history=[1, 2` - which
         * the host must drop rather than show, because a half-printed
         * value badged as a value is a lie about the program's state.
         * The rollback is deliberately left to the host: doing it here
         * would consume the one signal (len == CAP) that says truncation
         * happened at all. */
        return;
    }
    const mp_print_t pr = { NULL, py_globals_print };
    /* Every .py file the module carries, task or library: a library's
     * module-level state is the program's state as much as a task's, and
     * a file whose names were never listed would show no live values at
     * all in its editor. */
    for (uint32_t f = 0; f < WASMPLC_PY_TASK_COUNT + WASMPLC_PY_LIB_COUNT; f++) {
        int is_lib = f >= WASMPLC_PY_TASK_COUNT;
        mp_obj_t dict = is_lib ? py_lib_dict[f - WASMPLC_PY_TASK_COUNT] : py_task_dict[f];
        const char *fn = is_lib ? PY_LIBS[f - WASMPLC_PY_TASK_COUNT].file_name
                                : PY_TASKS[f].file_name;
        if (dict == MP_OBJ_NULL) {
            continue;
        }
        mp_map_t *map = &((mp_obj_dict_t *)MP_OBJ_TO_PTR(dict))->map;
        for (size_t i = 0; i < map->alloc; i++) {
            if (!mp_map_slot_is_filled(map, i)) {
                continue;
            }
            if (py_globals_len >= PY_GLOBALS_CAP) {
                break;   /* cheap stop, no unwind, when a name lands exactly full */
            }
            py_globals_print(NULL, fn, strlen(fn));
            py_globals_print(NULL, ":", 1);
            mp_obj_print_helper(&pr, map->table[i].key, PRINT_STR);
            py_globals_print(NULL, "=", 1);
            mp_obj_print_helper(&pr, map->table[i].value, PRINT_REPR);
            py_globals_print(NULL, "\n", 1);
        }
    }
    nlr_pop();
}

/* repr code can raise and allocate, so the body runs under the drive
 * like every other entry. */
__attribute__((export_name("wasmplc_py_globals"), visibility("default")))
uint32_t wasmplc_py_globals(void) {
    if (py_faulted) {
        return py_globals_len = 0;
    }
    wasmplc_drive(py_globals_body);
    return py_globals_len;
}

/* profile's per-task timing (wasmplc-core/spec/abi.md §3): idx is bridge-local. */
#if WASMPLC_PY_DEBUG
static int dbg_quiet;   /* running outside the tick's drive: never stop */
#endif

void wasmplc_py_task_run(uint32_t i) {
    if (i < WASMPLC_PY_TASK_COUNT && !py_faulted) {
        py_run_idx = i;
#if WASMPLC_PY_DEBUG
        /* Nothing resumes a stop here, and a run cut short at one would
         * be timed as if it were the task. */
        dbg_quiet = 1;
        wasmplc_drive(py_scan_body);
        dbg_quiet = 0;
#else
        wasmplc_drive(py_scan_body);
#endif
        if (py_faulted) {
            /* budget/profile called this directly - without the trap a
             * faulted task would read as an ultra-fast success, and a
             * measurement that lies is worse than none. The traceback is
             * already in the ring (py_fault above). */
            __builtin_trap();
        }
    }
}

#if WASMPLC_PY_DEBUG
/* ---- the trace hook and the debug exports -------------------------
 * (wasmplc_pause / wasmplc_paused / wasmplc_resume come
 * from mpy/eh/setjmp.h, which declares them under WASMPLC_PY_DEBUG.) */

static int32_t frame_depth(mp_obj_frame_t *f) {
    /* Not frame->back: upstream never populates it. The VM maintains
     * code_state->prev_state (vm.c under SETTRACE), which IS the Python
     * call chain. */
    int32_t d = 0;
    for (const mp_code_state_t *cs = f->code_state->prev_state; cs; cs = cs->prev_state) {
        d++;
    }
    return d;
}

static uint32_t frame_file_index(mp_obj_frame_t *frame) {
    /* The frame's source file, the way tracebacks resolve it: the
     * module context's qstr table, entry 0 (persistent-code layout). */
    qstr src = frame->code_state->fun_bc->context->constants.qstr_table[0];
    for (uint32_t i = 0; i < WASMPLC_PY_FILE_COUNT; i++) {
        if (py_file_qstr[i] == src) {
            return i;
        }
    }
    return 0xffffffffu;
}

static mp_obj_t trace_cb(mp_obj_t frame_in, mp_obj_t event_in, mp_obj_t arg) {
    (void)arg;
    if (!dbg_quiet && event_in == MP_OBJ_NEW_QSTR(MP_QSTR_line)
#ifdef WASMPLC_DBG_REPLAY
        /* replaying up to a stop: counted, not stopped at */
        && wasmplc_replay_event()
#endif
        ) {
        mp_obj_frame_t *frame = MP_OBJ_TO_PTR(frame_in);
        uint32_t file = frame_file_index(frame);
        uint32_t line = (uint32_t)frame->lineno;
        int32_t depth = frame_depth(frame);
        int hit = 0;
        switch (dbg_ctl.step_mode) {
        case DBG_STEP_LINE: hit = 1; break;
        case DBG_STEP_OVER: hit = depth <= dbg_ctl.step_depth; break;
        case DBG_STEP_OUT:  hit = depth < dbg_ctl.step_depth; break;
        default: break;
        }
        for (uint32_t i = 0; !hit && i < dbg_ctl.bp_count && i < DBG_MAX_BP; i++) {
            if (dbg_ctl.bp[i].file == file && dbg_ctl.bp[i].line == line) {
                hit = 1;
            }
        }
        if (hit) {
            dbg_ctl.cur_file = file;
            dbg_ctl.cur_line = line;
            dbg_ctl.cur_depth = depth;
            dbg_ctl.cur_task = WASMPLC_PY_FIRST_INDEX + py_run_idx;
            dbg_ctl.step_mode = DBG_STEP_OFF;  /* a step is one-shot */
            dbg_paused_frame = frame;
            dbg_paused_globals = frame->code_state->fun_bc->context->module.globals;
            dbg_ctl.paused = 1;
            gc_lock();                /* no collection while the stop
                                       * stands (the drive's depth is
                                       * also left raised) */
            wasmplc_pause();
            /* A stop does not return: it longjmps out of the run, and a
             * resume replays the run past this statement (the snapshot
             * also undoes the lock). Only an unarmed pause returns. */
            gc_unlock();
            dbg_ctl.paused = 0;
            dbg_paused_frame = NULL;
            dbg_paused_globals = NULL;
        }
    }
    /* Returned callable becomes the frame's local trace fn on 'call'
     * events - returning ourselves is what keeps line events coming. */
    return MP_OBJ_FROM_PTR(&trace_cb_obj);
}
MP_DEFINE_CONST_FUN_OBJ_3(trace_cb_obj, trace_cb);

/* Globals of the paused frame, "name=repr" lines into a linear-memory
 * buffer. Runs under the pause's gc_lock: an allocation that would need
 * a collection raises MemoryError instead, which the nlr catch turns
 * into a truncated listing rather than a corrupted heap. */
#define DBG_ENUM_CAP 4096u
static char dbg_enum_buf[DBG_ENUM_CAP];
static uint32_t dbg_enum_len;

__attribute__((export_name("wasmplc_dbg_enum_offset"), visibility("default")))
uint32_t wasmplc_dbg_enum_offset(void) { return (uint32_t)(uintptr_t)dbg_enum_buf; }

static void dbg_enum_print(void *env, const char *str, size_t len) {
    (void)env;
    for (size_t i = 0; i < len && dbg_enum_len < DBG_ENUM_CAP; i++) {
        dbg_enum_buf[dbg_enum_len++] = str[i];
    }
}

static void dbg_enum_body(void) {
    dbg_enum_len = 0;
    if (!dbg_paused_frame || !dbg_paused_globals) {
        return;
    }
    nlr_buf_t nlr;
    if (nlr_push(&nlr) != 0) {
        dbg_enum_print(NULL, "<enum aborted>\n", 15);
        return;
    }
    const mp_print_t pr = { NULL, dbg_enum_print };
    mp_map_t *map = &dbg_paused_globals->map;
    for (size_t i = 0; i < map->alloc; i++) {
        if (!mp_map_slot_is_filled(map, i)) {
            continue;
        }
        mp_obj_print_helper(&pr, map->table[i].key, PRINT_STR);
        dbg_enum_print(NULL, "=", 1);
        mp_obj_print_helper(&pr, map->table[i].value, PRINT_REPR);
        dbg_enum_print(NULL, "\n", 1);
    }
    nlr_pop();
}

/* repr code can raise and allocate, so the body runs under the drive
 * like everything else. */
__attribute__((export_name("wasmplc_dbg_enum"), visibility("default")))
uint32_t wasmplc_dbg_enum(void) {
    wasmplc_drive(dbg_enum_body);
    return dbg_enum_len;
}

/* Consumed by the glue's catch-up loop: 1 exactly once, when `tick`'s
 * python half was finished out-of-band by a resume. */
int wasmplc_py_tick_take_done(unsigned long tick) {
    if (dbg_tick_done && dbg_tick_done_tick == tick) {
        dbg_tick_done = 0;
        return 1;
    }
    return 0;
}

/* Continue from a stop: completes the stopped task body (or hits the
 * next pause), then runs the interrupted tick's remaining tasks.
 * Returns 1 if a stop stands again, 0 when the tick completed.
 *
 * The export, wasmplc_dbg_resume, is the glue's, and this is what it
 * calls for a stop in Python: the glue knows what else the tick has -
 * IEC tasks that stop too, regions and an image to copy out when the
 * tick is whole. */
uint32_t wasmplc_py_dbg_resume(void) {
    if (!wasmplc_paused()) {
        return 0;
    }
    wasmplc_resume();
    if (wasmplc_paused()) {
        return 1;   /* paused again inside the same body */
    }
    if (dbg_tick_pending) {
        wasmplc_py_tick(dbg_tick_tick);   /* the rest of the tick */
        if (wasmplc_paused()) {
            return 1;
        }
        dbg_tick_done = 1;
        dbg_tick_done_tick = dbg_tick_tick;
    }
    return 0;
}
#endif
"#;
