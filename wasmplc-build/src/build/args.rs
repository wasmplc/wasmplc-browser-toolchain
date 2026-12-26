//! wasmplc-build's command line, read as Python's argparse read it.
//!
//! The server and the tests run the toolchain with build.py's subcommands
//! and flags, and people read its errors: so the parse is argparse's own
//! algorithm (Python 3.12), cut to what build.py's parsers use - options
//! that take one value (stored or appended), flags, `choices`, `type=int`,
//! required options, positionals of one value and of one or more, and the
//! subcommand. What argparse does with them is kept: a long option may be
//! abbreviated to any unique prefix, `--opt=value` and `-oVALUE` are one
//! word, `--` ends the options, an argument the subcommand does not know
//! is refused by the top parser (`unrecognized arguments`), and every
//! error is the parser's usage, then `wasmplc-build[ sub]: error: ...`, exit 2.
//!
//! The program is named `wasmplc-build` in these texts since 2026-12-18; it
//! was `build.py`, as the Python named itself, while the port was checked
//! against the Python's output. The server relays them, and tests read them.

use std::collections::BTreeMap;

use regex::Regex;
use wasmplc_modkit::python_text::str_repr;

use super::help_text;
use super::python_behaviour::{pure_path_buf, Exit};

/// What an option does with what follows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    /// `store`: the last value given.
    Store,
    /// `append`: every value given, in order.
    Append,
    /// `store_true`.
    Flag,
    /// `-h`/`--help`.
    Help,
}

/// What argparse converts a value with (`type=`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ValueType {
    Text,
    /// `type=Path`: `Path(text)`, which never fails.
    Path,
    /// `type=int`.
    Int,
}

struct OptionSpec {
    strings: &'static [&'static str],
    dest: &'static str,
    action: Action,
    value_type: ValueType,
    choices: Option<&'static [&'static str]>,
    required: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Nargs {
    One,
    OneOrMore,
    /// The subcommand: its name, and everything after it for its parser.
    Parser,
}

struct PositionalSpec {
    dest: &'static str,
    nargs: Nargs,
    value_type: ValueType,
}

struct ParserSpec {
    prog: &'static str,
    usage: &'static str,
    help: &'static str,
    options: Vec<OptionSpec>,
    positionals: Vec<PositionalSpec>,
}

/// A value of the parsed namespace.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    None,
    Text(String),
    List(Vec<String>),
    Flag(bool),
    Int(i64),
}

/// The parsed command line: argparse's namespace, by `dest`.
#[derive(Clone, Debug, Default)]
pub struct Namespace {
    values: BTreeMap<&'static str, Value>,
}

impl Namespace {
    /// A text option, or None when it was not given (and has no default).
    pub fn text(&self, dest: &str) -> Option<String> {
        match self.values.get(dest) {
            Some(Value::Text(t)) => Some(t.clone()),
            _ => None,
        }
    }

    pub fn list(&self, dest: &str) -> Option<Vec<String>> {
        match self.values.get(dest) {
            Some(Value::List(l)) => Some(l.clone()),
            _ => None,
        }
    }

    pub fn flag(&self, dest: &str) -> bool {
        matches!(self.values.get(dest), Some(Value::Flag(true)))
    }

    pub fn int(&self, dest: &str) -> Option<i64> {
        match self.values.get(dest) {
            Some(Value::Int(n)) => Some(*n),
            _ => None,
        }
    }
}

const COMPILER_CHOICES: &[&str] = &["matiec", "iecf"];
/// `--exceptions`: wasm_eh.rs's `ExceptionForm` by name.
const EXCEPTION_FORMS: &[&str] = &["legacy", "exnref"];
// `aot` and `aot-targets` are the Rust toolchain's own (build.py had them
// only as functions, which a caller imported): what a check of the
// server's Native code compiles and names its flags with, without a
// Python.
const MODE_CHOICES: &[&str] = &[
    "spec",
    "st",
    "toolchain",
    "configuration",
    "aot",
    "aot-targets",
];

fn help_option() -> OptionSpec {
    OptionSpec {
        strings: &["-h", "--help"],
        dest: "help",
        action: Action::Help,
        value_type: ValueType::Text,
        choices: None,
        required: false,
    }
}

fn store(
    strings: &'static [&'static str],
    dest: &'static str,
    value_type: ValueType,
) -> OptionSpec {
    OptionSpec {
        strings,
        dest,
        action: Action::Store,
        value_type,
        choices: None,
        required: false,
    }
}

fn append(
    strings: &'static [&'static str],
    dest: &'static str,
    value_type: ValueType,
) -> OptionSpec {
    OptionSpec {
        action: Action::Append,
        ..store(strings, dest, value_type)
    }
}

fn flag(strings: &'static [&'static str], dest: &'static str) -> OptionSpec {
    OptionSpec {
        action: Action::Flag,
        ..store(strings, dest, ValueType::Text)
    }
}

fn choice(
    strings: &'static [&'static str],
    dest: &'static str,
    choices: &'static [&'static str],
) -> OptionSpec {
    OptionSpec {
        choices: Some(choices),
        ..store(strings, dest, ValueType::Text)
    }
}

fn out_option() -> OptionSpec {
    OptionSpec {
        required: true,
        ..store(&["-o", "--out"], "out", ValueType::Path)
    }
}

fn spec_parser(aot_targets: &'static [&'static str]) -> ParserSpec {
    ParserSpec {
        prog: "wasmplc-build spec",
        usage: help_text::SPEC_USAGE,
        help: help_text::SPEC_HELP,
        options: vec![
            help_option(),
            out_option(),
            flag(&["--aot"], "aot"),
            choice(&["--aot-target"], "aot_target", aot_targets),
        ],
        positionals: vec![
            PositionalSpec {
                dest: "spec",
                nargs: Nargs::One,
                value_type: ValueType::Path,
            },
            PositionalSpec {
                dest: "logic",
                nargs: Nargs::OneOrMore,
                value_type: ValueType::Path,
            },
        ],
    }
}

fn st_parser(aot_targets: &'static [&'static str]) -> ParserSpec {
    ParserSpec {
        prog: "wasmplc-build st",
        usage: help_text::ST_USAGE,
        help: help_text::ST_HELP,
        options: vec![
            help_option(),
            out_option(),
            choice(&["--compiler"], "compiler", COMPILER_CHOICES),
            store(&["--matiec-bin"], "matiec_bin", ValueType::Text),
            store(&["--matiec-lib"], "matiec_lib", ValueType::Text),
            store(&["--iecf-bin"], "iecf_bin", ValueType::Text),
            append(&["--iecf-extension"], "iecf_extension", ValueType::Text),
            store(&["--io-map"], "io_map", ValueType::Path),
            store(&["--globals"], "globals", ValueType::Path),
            store(&["--config"], "config", ValueType::Path),
            store(&["--controllers-dir"], "controllers_dir", ValueType::Path),
            store(&["--name"], "name", ValueType::Text),
            store(&["--version"], "version", ValueType::Text),
            flag(&["--aot"], "aot"),
            choice(&["--aot-target"], "aot_target", aot_targets),
            append(&["--py"], "py", ValueType::Path),
            store(&["--py-heap-kb"], "py_heap_kb", ValueType::Int),
            flag(&["--py-debug", "--debug"], "py_debug"),
            store(&["--source-map"], "source_map", ValueType::Path),
            choice(&["--exceptions"], "exceptions", EXCEPTION_FORMS),
        ],
        positionals: vec![PositionalSpec {
            dest: "source",
            nargs: Nargs::One,
            value_type: ValueType::Path,
        }],
    }
}

fn toolchain_parser() -> ParserSpec {
    ParserSpec {
        prog: "wasmplc-build toolchain",
        usage: help_text::TOOLCHAIN_USAGE,
        help: help_text::TOOLCHAIN_HELP,
        options: vec![
            help_option(),
            choice(&["--compiler"], "compiler", COMPILER_CHOICES),
            store(&["--matiec-bin"], "matiec_bin", ValueType::Text),
            store(&["--matiec-lib"], "matiec_lib", ValueType::Text),
            store(&["--iecf-bin"], "iecf_bin", ValueType::Text),
            append(&["--iecf-extension"], "iecf_extension", ValueType::Text),
        ],
        positionals: vec![],
    }
}

fn configuration_parser() -> ParserSpec {
    ParserSpec {
        prog: "wasmplc-build configuration",
        usage: help_text::CONFIGURATION_USAGE,
        help: help_text::CONFIGURATION_HELP,
        options: vec![
            help_option(),
            store(&["--config"], "config", ValueType::Path),
            store(&["--io-map"], "io_map", ValueType::Path),
            store(&["--globals"], "globals", ValueType::Path),
            append(&["--py-name"], "py_name", ValueType::Text),
        ],
        positionals: vec![],
    }
}

fn aot_parser(aot_targets: &'static [&'static str]) -> ParserSpec {
    ParserSpec {
        prog: "wasmplc-build aot",
        usage: help_text::AOT_USAGE,
        help: help_text::AOT_HELP,
        options: vec![
            help_option(),
            out_option(),
            choice(&["--aot-target"], "aot_target", aot_targets),
            store(&["--wamrc"], "wamrc", ValueType::Text),
        ],
        positionals: vec![PositionalSpec {
            dest: "wasm",
            nargs: Nargs::One,
            value_type: ValueType::Path,
        }],
    }
}

fn aot_targets_parser() -> ParserSpec {
    ParserSpec {
        prog: "wasmplc-build aot-targets",
        usage: help_text::AOT_TARGETS_USAGE,
        help: help_text::AOT_TARGETS_HELP,
        options: vec![help_option()],
        positionals: vec![],
    }
}

fn top_parser() -> ParserSpec {
    ParserSpec {
        prog: "wasmplc-build",
        usage: help_text::TOP_USAGE,
        help: help_text::TOP_HELP,
        options: vec![help_option()],
        positionals: vec![PositionalSpec {
            dest: "mode",
            nargs: Nargs::Parser,
            value_type: ValueType::Text,
        }],
    }
}

/// How the parse ended, when it did not give a namespace: help printed
/// (exit 0), or an error (exit 2) - both already written.
fn usage_error(parser: &ParserSpec, message: &str) -> Exit {
    Exit::message(format!("{}{}: error: {message}", parser.usage, parser.prog)).with_code(2)
}

impl Exit {
    fn with_code(mut self, code: i32) -> Self {
        self.code = code;
        self
    }
}

/// What a word of the command line is: a positional (`A`), an option
/// (`O`), or the `--` that ends the options (`-`).
#[derive(Clone, Debug)]
enum Word {
    Positional,
    /// Every option the word may be (more than one: ambiguous, said when
    /// it is reached); none: an option this parser does not know.
    Option(Vec<OptionMatch>),
    EndOfOptions,
}

/// One reading of an option word: argparse's `(action, option_string,
/// sep, explicit_arg)`.
#[derive(Clone, Debug)]
struct OptionMatch {
    option: usize,
    option_string: String,
    /// `=` when the value was written `--opt=value`, empty when written
    /// `-oVALUE`, None when there is none.
    sep: Option<String>,
    explicit: Option<String>,
}

impl Word {
    fn pattern(&self) -> char {
        match self {
            Word::Positional => 'A',
            Word::Option(_) => 'O',
            Word::EndOfOptions => '-',
        }
    }
}

/// The option strings of a parser, in argparse's order (`-h`, `--help`,
/// then each option's, as added): which option each is.
fn option_strings(parser: &ParserSpec) -> Vec<(&'static str, usize)> {
    parser
        .options
        .iter()
        .enumerate()
        .flat_map(|(i, o)| o.strings.iter().map(move |s| (*s, i)))
        .collect()
}

static NEGATIVE_NUMBER: std::sync::LazyLock<Regex> =
    std::sync::LazyLock::new(|| Regex::new(r"^-\d+$|^-\d*\.\d+$").expect("a valid pattern"));

/// argparse's `_parse_optional` and `_get_option_tuples` (3.12).
fn classify(parser: &ParserSpec, word: &str) -> Word {
    let strings = option_strings(parser);
    let find = |s: &str| strings.iter().find(|(o, _)| *o == s).map(|(_, i)| *i);
    let one = |option: usize, option_string: &str, sep: Option<&str>, explicit: Option<&str>| {
        Word::Option(vec![OptionMatch {
            option,
            option_string: option_string.to_owned(),
            sep: sep.map(str::to_owned),
            explicit: explicit.map(str::to_owned),
        }])
    };
    if word.is_empty() || !word.starts_with('-') {
        return Word::Positional;
    }
    if let Some(i) = find(word) {
        return one(i, word, None, None);
    }
    if word.chars().count() == 1 {
        return Word::Positional;
    }
    let (before, sep, after) = match word.split_once('=') {
        Some((b, a)) => (b, Some("="), Some(a)),
        None => (word, None, None),
    };
    if sep.is_some() {
        if let Some(i) = find(before) {
            return one(i, before, sep, after);
        }
    }
    // The options this word may be.
    let mut matches: Vec<OptionMatch> = Vec::new();
    if word[1..].starts_with('-') {
        for (s, i) in &strings {
            if s.starts_with(before) {
                matches.push(OptionMatch {
                    option: *i,
                    option_string: (*s).to_owned(),
                    sep: sep.map(str::to_owned),
                    explicit: after.map(str::to_owned),
                });
            }
        }
    } else {
        let short_prefix: String = word.chars().take(2).collect();
        let short_explicit: String = word.chars().skip(2).collect();
        for (s, i) in &strings {
            if *s == short_prefix {
                matches.push(OptionMatch {
                    option: *i,
                    option_string: (*s).to_owned(),
                    sep: Some(String::new()),
                    explicit: Some(short_explicit.clone()),
                });
            } else if s.starts_with(before) {
                matches.push(OptionMatch {
                    option: *i,
                    option_string: (*s).to_owned(),
                    sep: sep.map(str::to_owned),
                    explicit: after.map(str::to_owned),
                });
            }
        }
    }
    if !matches.is_empty() {
        return Word::Option(matches);
    }
    if NEGATIVE_NUMBER.is_match(word) || word.contains(' ') {
        return Word::Positional;
    }
    Word::Option(Vec::new())
}

/// `argument -o/--out: ...` - an option by all its strings, a positional
/// by its dest.
fn argument_error(parser: &ParserSpec, name: &str, message: &str) -> Exit {
    usage_error(parser, &format!("argument {name}: {message}"))
}

/// `int(text)`: surrounding whitespace, a sign and `_` between digits.
fn python_int(text: &str) -> Option<i64> {
    crate::wasmplc_capabilities::python_int_of_text(text)
}

fn convert(
    parser: &ParserSpec,
    name: &str,
    value_type: ValueType,
    choices: Option<&[&str]>,
    text: &str,
) -> Result<Value, Exit> {
    let value = match value_type {
        ValueType::Text => Value::Text(text.to_owned()),
        ValueType::Path => Value::Text(pure_path_buf(text).to_string_lossy().into_owned()),
        ValueType::Int => match python_int(text) {
            Some(n) => Value::Int(n),
            None => {
                return Err(argument_error(
                    parser,
                    name,
                    &format!("invalid int value: {}", str_repr(text)),
                ))
            }
        },
    };
    if let Some(choices) = choices {
        if !choices.contains(&text) {
            return Err(argument_error(
                parser,
                name,
                &format!(
                    "invalid choice: {} (choose from {})",
                    str_repr(text),
                    choices.join(", ")
                ),
            ));
        }
    }
    Ok(value)
}

/// What a parse gave: the namespace, and the words nobody took.
struct Parsed {
    namespace: Namespace,
    extras: Vec<String>,
}

/// The subcommand chosen, and its namespace.
pub struct CommandLine {
    pub mode: String,
    pub namespace: Namespace,
}

/// Help asked for: its text, for stdout, then exit 0.
pub enum ParseEnd {
    Help(&'static str),
    Error(Exit),
}

impl From<Exit> for ParseEnd {
    fn from(e: Exit) -> Self {
        ParseEnd::Error(e)
    }
}

/// argparse's `_parse_known_args`, for one parser.
fn parse_known(
    parser: &ParserSpec,
    args: &[String],
    aot_targets: &'static [&'static str],
    mode: &mut Option<String>,
) -> Result<Parsed, ParseEnd> {
    let mut namespace = Namespace::default();
    for o in &parser.options {
        let default = match (o.action, o.dest) {
            (Action::Flag, _) => Value::Flag(false),
            (_, "aot_target") => Value::Text("host".into()),
            (_, "version") => Value::Text(super::DEFAULT_VERSION.into()),
            (_, "py") => Value::List(Vec::new()),
            (_, "py_heap_kb") => Value::Int(48),
            _ => Value::None,
        };
        if o.action != Action::Help {
            namespace.values.insert(o.dest, default);
        }
    }

    // Each word's kind; after `--`, every word is a positional.
    let mut words = Vec::with_capacity(args.len());
    let mut ended = false;
    for word in args {
        if ended {
            words.push(Word::Positional);
        } else if word == "--" {
            words.push(Word::EndOfOptions);
            ended = true;
        } else {
            words.push(classify(parser, word));
        }
    }
    let pattern: String = words.iter().map(Word::pattern).collect();
    let option_indices: Vec<usize> = words
        .iter()
        .enumerate()
        .filter(|(_, w)| matches!(w, Word::Option(_)))
        .map(|(i, _)| i)
        .collect();

    let mut seen: Vec<String> = Vec::new();
    let mut extras: Vec<String> = Vec::new();
    let mut positionals: Vec<&PositionalSpec> = parser.positionals.iter().collect();

    // consume_positionals: as many positionals as the words from `start`
    // can feed, each taking its share.
    let mut consume_positionals = |start: usize,
                                   positionals: &mut Vec<&PositionalSpec>,
                                   namespace: &mut Namespace,
                                   seen: &mut Vec<String>,
                                   extras: &mut Vec<String>|
     -> Result<usize, ParseEnd> {
        let rest = &pattern[start..];
        let mut counts: Vec<usize> = Vec::new();
        for take in (1..=positionals.len()).rev() {
            let regex: String = positionals[..take]
                .iter()
                .map(|p| match p.nargs {
                    Nargs::One => "(-*A-*)",
                    Nargs::OneOrMore => "(-*A[A-]*)",
                    Nargs::Parser => "(-*A[-AO]*)",
                })
                .collect();
            let regex = Regex::new(&format!("^{regex}")).expect("a valid pattern");
            if let Some(found) = regex.captures(rest) {
                counts = (1..found.len())
                    .map(|g| found.get(g).map_or(0, |m| m.len()))
                    .collect();
                break;
            }
        }
        let mut at = start;
        for count in &counts {
            let positional = positionals.remove(0);
            let mut values: Vec<String> = args[at..at + count].to_vec();
            at += count;
            seen.push(positional.dest.to_owned());
            if positional.nargs != Nargs::Parser {
                if let Some(i) = values.iter().position(|v| v == "--") {
                    values.remove(i);
                }
            }
            match positional.nargs {
                Nargs::One => {
                    let v = convert(
                        parser,
                        positional.dest,
                        positional.value_type,
                        None,
                        &values[0],
                    )?;
                    namespace.values.insert(positional.dest, v);
                }
                Nargs::OneOrMore => {
                    let mut list = Vec::new();
                    for text in &values {
                        if let Value::Text(t) =
                            convert(parser, positional.dest, positional.value_type, None, text)?
                        {
                            list.push(t);
                        }
                    }
                    namespace.values.insert(positional.dest, Value::List(list));
                }
                Nargs::Parser => {
                    let name = values[0].clone();
                    convert(
                        parser,
                        positional.dest,
                        ValueType::Text,
                        Some(MODE_CHOICES),
                        &name,
                    )?;
                    let sub = match name.as_str() {
                        "spec" => spec_parser(aot_targets),
                        "st" => st_parser(aot_targets),
                        "toolchain" => toolchain_parser(),
                        "aot" => aot_parser(aot_targets),
                        "aot-targets" => aot_targets_parser(),
                        _ => configuration_parser(),
                    };
                    *mode = Some(name);
                    let parsed = parse_known(&sub, &values[1..], aot_targets, &mut None)?;
                    for (k, v) in parsed.namespace.values {
                        namespace.values.insert(k, v);
                    }
                    extras.extend(parsed.extras);
                }
            }
        }
        Ok(at)
    };

    let max_option = option_indices.last().copied();
    let mut start = 0usize;
    // The subcommand's extras come after the top parser's own.
    let mut sub_extras: Vec<String> = Vec::new();
    while max_option.is_some_and(|m| start <= m) {
        let next_option = *option_indices
            .iter()
            .find(|&&i| i >= start)
            .expect("an option ahead");
        if start != next_option {
            let end = consume_positionals(
                start,
                &mut positionals,
                &mut namespace,
                &mut seen,
                &mut sub_extras,
            )?;
            if end > start {
                start = end;
                continue;
            }
            start = end;
        }
        if !option_indices.contains(&start) {
            extras.extend(args[start..next_option].iter().cloned());
            start = next_option;
        }
        // consume_optional
        let Word::Option(readings) = words[start].clone() else {
            unreachable!("an option index")
        };
        if readings.len() > 1 {
            let names: Vec<&str> = readings.iter().map(|m| m.option_string.as_str()).collect();
            return Err(usage_error(
                parser,
                &format!(
                    "ambiguous option: {} could match {}",
                    args[start],
                    names.join(", ")
                ),
            )
            .into());
        }
        let Some(reading) = readings.into_iter().next() else {
            extras.push(args[start].clone());
            start += 1;
            continue;
        };
        let mut index = reading.option;
        let mut option_string = reading.option_string;
        let mut sep = reading.sep;
        let mut explicit = reading.explicit;
        let mut to_take: Vec<(usize, Vec<String>)> = Vec::new();
        let stop;
        loop {
            let spec = &parser.options[index];
            let takes_value = matches!(spec.action, Action::Store | Action::Append);
            let name = spec.strings.join("/");
            if let Some(given) = explicit.clone() {
                let single_dash = !option_string[1..].starts_with('-');
                if !takes_value && single_dash && !given.is_empty() {
                    // `-hx`: flags written together, argparse's way.
                    if sep.as_deref().is_some_and(|s| !s.is_empty()) || given.starts_with('-') {
                        return Err(argument_error(
                            parser,
                            &name,
                            &format!("ignored explicit argument {}", str_repr(&given)),
                        )
                        .into());
                    }
                    to_take.push((index, Vec::new()));
                    let first = given.chars().next().unwrap_or_default();
                    let next = format!("-{first}");
                    let rest: String = given.chars().skip(1).collect();
                    let strings = option_strings(parser);
                    match strings.iter().find(|(s, _)| *s == next) {
                        Some((_, i)) => {
                            index = *i;
                            option_string = next;
                            if rest.is_empty() {
                                sep = None;
                                explicit = None;
                            } else if let Some(value) = rest.strip_prefix('=') {
                                sep = Some("=".into());
                                explicit = Some(value.to_owned());
                            } else {
                                sep = Some(String::new());
                                explicit = Some(rest);
                            }
                            continue;
                        }
                        None => {
                            extras.push(format!("-{given}"));
                            stop = start + 1;
                            break;
                        }
                    }
                } else if takes_value {
                    to_take.push((index, vec![given]));
                    stop = start + 1;
                    break;
                } else {
                    return Err(argument_error(
                        parser,
                        &name,
                        &format!("ignored explicit argument {}", str_repr(&given)),
                    )
                    .into());
                }
            }
            if takes_value {
                if pattern[start + 1..].starts_with('A') {
                    to_take.push((index, vec![args[start + 1].clone()]));
                    stop = start + 2;
                } else {
                    return Err(argument_error(parser, &name, "expected one argument").into());
                }
            } else {
                to_take.push((index, Vec::new()));
                stop = start + 1;
            }
            break;
        }
        for (i, values) in to_take {
            let spec = &parser.options[i];
            let name = spec.strings.join("/");
            seen.push(name.clone());
            match spec.action {
                Action::Help => return Err(ParseEnd::Help(parser.help)),
                Action::Flag => {
                    namespace.values.insert(spec.dest, Value::Flag(true));
                }
                Action::Store => {
                    let v = convert(parser, &name, spec.value_type, spec.choices, &values[0])?;
                    namespace.values.insert(spec.dest, v);
                }
                Action::Append => {
                    let v = convert(parser, &name, spec.value_type, spec.choices, &values[0])?;
                    let Value::Text(text) = v else {
                        unreachable!("append takes text")
                    };
                    match namespace.values.get_mut(spec.dest) {
                        Some(Value::List(list)) => list.push(text),
                        _ => {
                            namespace.values.insert(spec.dest, Value::List(vec![text]));
                        }
                    }
                }
            }
        }
        start = stop;
    }
    let stop = consume_positionals(
        start,
        &mut positionals,
        &mut namespace,
        &mut seen,
        &mut sub_extras,
    )?;
    extras.extend(args[stop..].iter().cloned());
    extras.extend(sub_extras);

    // Required: every positional, and `-o/--out`, in the order they were
    // added (help first, then each as build.py adds it).
    let mut missing: Vec<String> = Vec::new();
    let mut order: Vec<((usize, usize), String)> = Vec::new();
    for p in &parser.positionals {
        order.push((positional_order(parser, p.dest), p.dest.to_owned()));
    }
    for o in &parser.options {
        if o.required {
            order.push((option_order(parser, o.dest), o.strings.join("/")));
        }
    }
    order.sort();
    for (_, name) in order {
        if !seen.contains(&name) {
            missing.push(name);
        }
    }
    if !missing.is_empty() {
        return Err(usage_error(
            parser,
            &format!(
                "the following arguments are required: {}",
                missing.join(", ")
            ),
        )
        .into());
    }
    Ok(Parsed { namespace, extras })
}

/// Where build.py added a positional among the parser's actions: `spec`
/// and `logic` and `source` come before every option but `-h`, `mode`
/// after `-h`.
fn positional_order(parser: &ParserSpec, dest: &str) -> (usize, usize) {
    let i = parser
        .positionals
        .iter()
        .position(|p| p.dest == dest)
        .unwrap_or(0);
    (1, i)
}

fn option_order(parser: &ParserSpec, dest: &str) -> (usize, usize) {
    let i = parser
        .options
        .iter()
        .position(|o| o.dest == dest)
        .unwrap_or(0);
    (2, i)
}

/// The command line, parsed: `ap.parse_args()`.
pub fn parse(
    args: &[String],
    aot_targets: &'static [&'static str],
) -> Result<CommandLine, ParseEnd> {
    let top = top_parser();
    let mut mode = None;
    let parsed = parse_known(&top, args, aot_targets, &mut mode)?;
    if !parsed.extras.is_empty() {
        return Err(usage_error(
            &top,
            &format!("unrecognized arguments: {}", parsed.extras.join(" ")),
        )
        .into());
    }
    Ok(CommandLine {
        mode: mode.expect("a required subcommand"),
        namespace: parsed.namespace,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const TARGETS: &[&str] = &["esp32s3", "host", "rp2040", "stm32f7_fpu", "stm32f7_vfp"];

    fn words(line: &str) -> Vec<String> {
        line.split_whitespace().map(str::to_owned).collect()
    }

    fn error(line: &str) -> String {
        match parse(&words(line), TARGETS) {
            Err(ParseEnd::Error(e)) => {
                assert_eq!(e.code, 2);
                e.message.unwrap().lines().last().unwrap().to_owned()
            }
            Err(ParseEnd::Help(_)) => "help".into(),
            Ok(_) => "ok".into(),
        }
    }

    /// Flags written together, as Python 3.12 reads them: a letter it does
    /// not know goes to the extras with the rest, and the flags before it
    /// still act (`-hx` prints the help); `-h=x` and `-h-x` are refused.
    #[test]
    fn flags_written_together_are_python_3_12_s() {
        assert_eq!(error("st x -o y -hx"), "help");
        assert_eq!(
            error("st x -o y -h=x"),
            "wasmplc-build st: error: argument -h/--help: ignored explicit argument 'x'"
        );
        assert_eq!(
            error("st x -o y -h-x"),
            "wasmplc-build st: error: argument -h/--help: ignored explicit argument '-x'"
        );
    }

    #[test]
    fn errors_are_argparse_s() {
        assert_eq!(
            error(""),
            "wasmplc-build: error: the following arguments are required: mode"
        );
        assert_eq!(
            error("bogus"),
            "wasmplc-build: error: argument mode: invalid choice: 'bogus' (choose from spec, st, toolchain, configuration, aot, aot-targets)"
        );
        assert_eq!(
            error("st"),
            "wasmplc-build st: error: the following arguments are required: source, -o/--out"
        );
        assert_eq!(
            error("spec a"),
            "wasmplc-build spec: error: the following arguments are required: logic, -o/--out"
        );
        assert_eq!(
            error("st x -o y extra"),
            "wasmplc-build: error: unrecognized arguments: extra"
        );
        assert_eq!(
            error("--foo st x -o y"),
            "wasmplc-build: error: unrecognized arguments: --foo"
        );
        assert_eq!(
            error("st x -o y --aot=1"),
            "wasmplc-build st: error: argument --aot: ignored explicit argument '1'"
        );
        assert_eq!(
            error("st x -o y --p z"),
            "wasmplc-build st: error: ambiguous option: --p could match --py, --py-heap-kb, --py-debug"
        );
        assert_eq!(
            error("st x -o"),
            "wasmplc-build st: error: argument -o/--out: expected one argument"
        );
        assert_eq!(
            error("st x -o y --py-heap-kb z"),
            "wasmplc-build st: error: argument --py-heap-kb: invalid int value: 'z'"
        );
        assert_eq!(error("st -h"), "help");
    }

    #[test]
    fn values_are_read_as_argparse_reads_them() {
        let line = parse(
            &words("st ./a//x.st --comp=matiec -oout/y.wasm --py a.py --py b.py --py-heap-kb 1_0 --debug"),
            TARGETS,
        )
        .ok()
        .unwrap();
        assert_eq!(line.mode, "st");
        let ns = line.namespace;
        assert_eq!(ns.text("source").unwrap(), "a/x.st");
        assert_eq!(ns.text("compiler").unwrap(), "matiec");
        assert_eq!(ns.text("out").unwrap(), "out/y.wasm");
        assert_eq!(ns.list("py").unwrap(), vec!["a.py", "b.py"]);
        assert_eq!(ns.int("py_heap_kb"), Some(10));
        assert!(ns.flag("py_debug"));
        assert_eq!(ns.text("aot_target").unwrap(), "host");
        assert_eq!(ns.text("version").unwrap(), "0.0.0");

        let spec = parse(&words("spec a.json -o out b.c c.c"), TARGETS)
            .ok()
            .unwrap();
        assert_eq!(spec.namespace.list("logic").unwrap(), vec!["b.c", "c.c"]);
    }
}
