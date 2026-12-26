//! build - the toolchain's pipeline: variables + scan logic -> a real
//! ABI-conformant wasm32 module (../../build.py, ported). Two ways of
//! giving that logic, and two subcommands besides:
//!
//! ```text
//! wasmplc-build spec SPEC.json LOGIC.c [LOGIC2.c ...] -o OUT.wasm
//! ```
//! Hand-written C, shaped like matiec output, against a hand-written JSON
//! variable spec (modkit's gen_layout). The stand-in used before matiec
//! was wired in - still useful without an IEC compiler installed.
//!
//! ```text
//! wasmplc-build st SOURCE.st -o OUT.wasm [--iecf-bin PATH/to/iecf]
//! ```
//! Real ST source, compiled by an IEC compiler - an external binary
//! (wasmplc-toolchain/wasmplc-build/IECF.md, wasmplc-toolchain/wasmplc-build/MATIEC.md) - into the same ABI-conformant
//! module. `--compiler` / WASMPLC_COMPILER chooses it: iecf unless said
//! (`--iecf-bin` / WASMPLC_IECF_BIN, through iecf_glue.c), or matiec
//! (`--matiec-bin`/`--matiec-lib` / WASMPLC_MATIEC_DIR, through
//! matiec_glue.c); wasmplc-core/spec/abi-revision.md §11. What is around
//! it, before and after, is the same for both.
//!
//! `toolchain` prints the configured compiler, its version and what it
//! can do, as JSON; `configuration` the CONFIGURATION a build generates.
//!
//! ```text
//! wasmplc-build aot IN.wasm -o OUT.aot [--aot-target T] [--wamrc PATH]
//! wasmplc-build aot-targets
//! ```
//! `aot` compiles a module ahead of time with wamrc for a target, as a
//! build's `--aot` does ([`aot_compile`]): the target's flags, every
//! WasmPLC custom section kept, an ARM module's float marks. `aot-targets`
//! prints the targets ([`AOT_TARGETS`], in its order) as a JSON list of
//! `{name, args, note, arch, icache_bytes, floats: {hard_abi, uses_fpu}
//! or null, doubles_only}` - `args` the target's wamrc flags. build.py had
//! these only as functions a caller imported; a check of what the server
//! compiles for a controller asks them here.
//!
//! Both build paths converge on the same wasm_sections custom-section
//! injection, so anything downstream (wasmplc-runtime-linux/scan_engine,
//! server/) can't tell which one produced a given module.
//!
//! The command line, its texts (`wasmplc-build: ...`, argparse's usage and
//! errors, exit 2), the files written and the order of what is printed are
//! build.py's: [`run`] is `main()`. The program calls itself `build.py` in
//! what it prints, as the Python did - the server relays the messages, and
//! tests read them.
//!
//! # Where the toolchain's files are
//!
//! The glue C, its headers, `mpy/` and the graphical generator are read at
//! run time from the toolchain folder ([`toolchain_dir`]):
//! `WASMPLC_TOOLCHAIN_DIR`, else the checkout the running binary was built
//! in, else the folder this crate was built from. The module kit's
//! `libm/` and `printf/` are two folders up from it, at
//! `wasmplc-toolchain/modkit` ([`modkit_dir`]), as build.py found them.
//!
//! # Public API (what plctest and the tests took from build.py)
//!
//! - `pub fn run(argv: &[String]) -> i32` - `main()`: the exit code, with
//!   everything printed.
//! - `pub fn toolchain_dir() -> PathBuf`, `pub fn modkit_dir() -> PathBuf`
//! - `pub const DEFAULT_VERSION: &str`
//! - `pub use compilers::{COMPILERS, matiec_env, compiler_name,
//!   iecf_extensions}` - `matiec_env() -> (Option<String>, Option<String>)`
//! - `pub use aot::{AOT_TARGETS, AotTarget, ArmFloats, WASMPLC_CUSTOM_SECTIONS,
//!   aot_target, stamp_aot_arm_floats, wasm_float_ops, aot_target_for_module,
//!   aot_target_archs, wamrc_bin, aot_text_size, aot_text_relocations, aot_compile,
//!   cache_fit_note}`
//! - `pub use compile::{compile_wasm, CompileOptions, compile_jobs,
//!   WASM_FEATURES, wasm_feature_flags, reused_objects_dir,
//!   shared_objects_dir, reused_object_key}`
//! - `pub fn maybe_aot(aot: bool, aot_target: Option<&str>, out: &Path) -> Result<(), Exit>`
//!   (the Python's `_maybe_aot(args)`)
//! - `pub fn resolve_mpy(debug: bool) -> Result<(PathBuf, PathBuf), Exit>`
//! - `pub use python_behaviour::{Exit, flush_stdout}` - how a function
//!   here ends the build (`sys.exit`), and the stdout it prints to,
//!   buffered as Python's was.

mod aot;
mod args;
mod compile;
mod compilers;
mod help_text;
mod hot_funcs;
mod wasm_eh;
pub mod wasm_tool;
mod python_behaviour;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};
use wasmplc_modkit::gen_layout;
use wasmplc_modkit::python_text::{dumps, python_repr, str_repr};
use wasmplc_modkit::wasm_cc;
use wasmplc_modkit::wasm_sections::inject_identity_and_symbols;

pub use aot::{
    aot_compile, aot_target, aot_target_archs, aot_target_for_module, aot_text_relocations,
    aot_text_size,
    cache_fit_note, fastest_task_us, hot_funcs_flag, stamp_aot_arm_floats, wamrc_bin, wasm_float_ops, which,
    AotTarget, ArmFloats, NotWalkable, AOT_E_FLAGS_AT, AOT_E_MACHINE_AT, AOT_SECTION_TYPE_TEXT,
    AOT_TARGETS, AOT_TARGET_NAMES_SORTED, EF_ARM_ABI_FLOAT_HARD, EM_ARM, WASMPLC_AOT_ARM_USES_FPU,
    WASMPLC_CUSTOM_SECTIONS,
};
pub use compile::{
    compile_jobs, compile_wasm, find_wasi_compiler, find_wasm_compiler, reused_object_key,
    reused_objects_dir, shared_objects_dir, wasm_feature_flags, CompileOptions, WASM_FEATURES,
};
pub use compilers::{
    compiler_name, iecf_extensions, matiec_env, Compiled, Compiler, Front, Object, COMPILERS,
};
pub use python_behaviour::{flush_stdout, Exit};

use python_behaviour::{
    eprint, file_name, os_error_class, os_error_text, path_text, print, print_flush, pure_path_buf,
    read_text, read_text_lossy, read_text_or_traceback, resolve, stem, suffix, with_suffix,
};

use crate::loop_check::{check_files, format_report};
use crate::matiec_tasks::{PY_IDLE_INSTANCE, PY_IDLE_POU};
use crate::project_globals::{check_names, parse_globals, splice_globals, GLOBALS_FILE_NAME};
use crate::project_io::{
    generate_io_manifest, io_globals, output_safe_state_warnings, parse_io_map, python_json_loads,
    splice_external_blocks, splice_global_block,
};
use crate::py_tasks::{self, PyTasksError};
use crate::task_config::generate_configuration;
use crate::wasmplc_capabilities::{self, counts_as_true, python_str};

/// What `--version` means "not given". The project's own version wins
/// over it (see the identity in `cmd_st`); an explicit flag wins over both.
pub const DEFAULT_VERSION: &str = "0.0.0";

// ---- where the toolchain's files are ---------------------------------------

/// The toolchain folder (the Python's `TOOLCHAIN_DIR`, build.py's own
/// folder): the glue C, its headers, `mpy/`, the graphical generator.
///
/// `WASMPLC_TOOLCHAIN_DIR` first - the server sets it, and names this
/// folder; else the checkout the running binary was built in
/// (`<repo>/target/<profile>/wasmplc-build`, its `<repo>/wasmplc-build`:
/// the folder was `toolchain/`, in the server's repository, until
/// 2026-12-26); else the folder this crate was built from, for its tests.
pub fn toolchain_dir() -> PathBuf {
    if let Some(named) = std::env::var_os("WASMPLC_TOOLCHAIN_DIR").filter(|n| !n.is_empty()) {
        return PathBuf::from(named);
    }
    if let Ok(exe) = std::env::current_exe() {
        for ancestor in exe.ancestors().skip(1) {
            let candidate = ancestor.join("wasmplc-build");
            if candidate.join("iecf_glue.c").is_file() {
                return candidate;
            }
        }
    }
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// The module kit (wasmplc-toolchain/modkit): its libm/ and printf/, in the
/// folder beside this one - in the repository, in a package and in the
/// file system a browser builds in alike. (It was wasmplc-core's, two
/// folders up, until 2026-12-26.)
pub fn modkit_dir() -> PathBuf {
    toolchain_dir()
        .parent()
        .map_or_else(|| PathBuf::from("/"), Path::to_path_buf)
        .join("modkit")
}

/// `sorted(directory.glob("*" + suffix))`: hidden names too, as pathlib
/// matches them; an unreadable directory has none.
pub(crate) fn glob_suffix(directory: &Path, name_suffix: &str) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(directory)
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .filter(|e| e.file_name().to_string_lossy().ends_with(name_suffix))
                .map(|e| directory.join(e.file_name()))
                .collect()
        })
        .unwrap_or_default();
    found.sort();
    found
}

/// `sorted(directory.rglob("*" + suffix))`, sorted as pathlib sorts: by
/// parts.
fn rglob_suffix(directory: &Path, name_suffix: &str) -> Vec<PathBuf> {
    fn walk(dir: &Path, name_suffix: &str, found: &mut Vec<PathBuf>, depth: usize) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.filter_map(Result::ok) {
            let path = dir.join(entry.file_name());
            if entry.file_name().to_string_lossy().ends_with(name_suffix) {
                found.push(path.clone());
            }
            if depth < 64 && path.is_dir() {
                walk(&path, name_suffix, found, depth + 1);
            }
        }
    }
    let mut found = Vec::new();
    walk(directory, name_suffix, &mut found, 0);
    found.sort();
    found
}

// ---- the parsed command line -----------------------------------------------

/// build.py's argparse namespace, typed. Absent options are None, or the
/// default build.py gives them.
#[derive(Clone, Debug, Default)]
pub struct Args {
    pub spec: Option<PathBuf>,
    pub logic: Vec<PathBuf>,
    pub source: Option<PathBuf>,
    pub out: Option<PathBuf>,
    pub compiler: Option<String>,
    pub matiec_bin: Option<String>,
    pub matiec_lib: Option<String>,
    pub iecf_bin: Option<String>,
    pub iecf_extension: Vec<String>,
    pub io_map: Option<PathBuf>,
    pub globals: Option<PathBuf>,
    pub config: Option<PathBuf>,
    pub controllers_dir: Option<PathBuf>,
    pub name: Option<String>,
    pub version: String,
    pub aot: bool,
    pub aot_target: String,
    pub py: Vec<PathBuf>,
    pub py_heap_kb: i64,
    pub py_debug: bool,
    pub source_map: Option<PathBuf>,
    /// `--exceptions`: the form of wasm exceptions, over the project's.
    pub exceptions: Option<String>,
    pub py_name: Vec<String>,
    /// `aot`'s module, and the wamrc it is told.
    pub wasm: Option<PathBuf>,
    pub wamrc: Option<String>,
}

impl Args {
    fn from_namespace(ns: &args::Namespace) -> Self {
        let path = |dest: &str| ns.text(dest).map(PathBuf::from);
        let paths = |dest: &str| {
            ns.list(dest)
                .unwrap_or_default()
                .into_iter()
                .map(PathBuf::from)
                .collect()
        };
        Args {
            spec: path("spec"),
            logic: paths("logic"),
            source: path("source"),
            out: path("out"),
            compiler: ns.text("compiler"),
            matiec_bin: ns.text("matiec_bin"),
            matiec_lib: ns.text("matiec_lib"),
            iecf_bin: ns.text("iecf_bin"),
            iecf_extension: ns.list("iecf_extension").unwrap_or_default(),
            io_map: path("io_map"),
            globals: path("globals"),
            config: path("config"),
            controllers_dir: path("controllers_dir"),
            name: ns.text("name"),
            version: ns
                .text("version")
                .unwrap_or_else(|| DEFAULT_VERSION.to_owned()),
            aot: ns.flag("aot"),
            aot_target: ns.text("aot_target").unwrap_or_else(|| "host".to_owned()),
            py: paths("py"),
            py_heap_kb: ns.int("py_heap_kb").unwrap_or(48),
            py_debug: ns.flag("py_debug"),
            source_map: path("source_map"),
            exceptions: ns.text("exceptions"),
            py_name: ns.list("py_name").unwrap_or_default(),
            wasm: path("wasm"),
            wamrc: ns.text("wamrc"),
        }
    }
}

/// `main()`: parse the command line and run the subcommand. Returns the
/// exit code; everything is printed, stdout flushed.
pub fn run(argv: &[String]) -> i32 {
    let outcome = match args::parse(argv, &AOT_TARGET_NAMES_SORTED) {
        Ok(line) => {
            let parsed = Args::from_namespace(&line.namespace);
            match line.mode.as_str() {
                "spec" => cmd_spec(&parsed),
                "st" => cmd_st(&parsed),
                "toolchain" => cmd_toolchain(&parsed),
                "aot" => cmd_aot(&parsed),
                "aot-targets" => cmd_aot_targets(),
                _ => cmd_configuration(&parsed),
            }
        }
        Err(args::ParseEnd::Help(text)) => {
            {
                use std::io::Write;
                flush_stdout();
                let mut out = std::io::stdout().lock();
                let _ = out.write_all(text.as_bytes());
                let _ = out.flush();
            }
            Ok(())
        }
        Err(args::ParseEnd::Error(exit)) => Err(exit),
    };
    match outcome {
        Ok(()) => {
            flush_stdout();
            0
        }
        Err(exit) => {
            if let Some(message) = &exit.message {
                eprint(message);
            }
            flush_stdout();
            exit.code
        }
    }
}

// ---- helpers ---------------------------------------------------------------

/// `str.rstrip()`: Python's whitespace, which has the separators
/// `\x1c`-`\x1f` that Rust's does not.
fn python_rstrip(text: &str) -> &str {
    text.trim_end_matches(crate::matiec_values::is_python_space)
}

fn os_failure(error: &std::io::Error, path: &Path) -> Exit {
    Exit::uncaught(os_error_class(error), os_error_text(error, path))
}

/// `int(value)` of a JSON value where the Python caught nothing: a
/// failure is the traceback's last line.
fn python_int_value(value: &Value) -> Result<i64, Exit> {
    match value {
        Value::Bool(b) => Ok(i64::from(*b)),
        Value::Number(n) => n
            .as_i64()
            .or_else(|| {
                n.as_f64()
                    .filter(|f| f.is_finite())
                    .map(|f| f.trunc() as i64)
            })
            .ok_or_else(|| {
                Exit::uncaught("OverflowError", "cannot convert float infinity to integer")
            }),
        Value::String(s) => wasmplc_capabilities::python_int_of_text(s).ok_or_else(|| {
            Exit::uncaught(
                "ValueError",
                format!("invalid literal for int() with base 10: {}", str_repr(s)),
            )
        }),
        other => Err(Exit::uncaught(
            "TypeError",
            format!(
                "int() argument must be a string, a bytes-like object or a real number, not '{}'",
                python_type_name(other)
            ),
        )),
    }
}

fn python_type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "NoneType",
        Value::Bool(_) => "bool",
        Value::Number(n) if n.is_f64() => "float",
        Value::Number(_) => "int",
        Value::String(_) => "str",
        Value::Array(_) => "list",
        Value::Object(_) => "dict",
    }
}

/// `json.loads(path.read_text())`, each failure as Python said it: an
/// OSError, a UnicodeDecodeError or a JSONDecodeError (both ValueError).
#[derive(Debug)]
enum JsonFileError {
    Os(String),
    Value(String),
}

impl std::fmt::Display for JsonFileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            JsonFileError::Os(text) | JsonFileError::Value(text) => f.write_str(text),
        }
    }
}

fn load_json_file(path: &Path) -> Result<Value, JsonFileError> {
    let text = match read_text(path) {
        Ok(text) => text,
        Err(python_behaviour::ReadTextError::Os(text, _)) => return Err(JsonFileError::Os(text)),
        Err(python_behaviour::ReadTextError::Decode(text)) => {
            return Err(JsonFileError::Value(text))
        }
    };
    python_json_loads(&text).map_err(|e| JsonFileError::Value(e.to_string()))
}

/// A failure of `py_tasks` where the build caught SpecError alone.
fn py_failure(error: PyTasksError) -> Exit {
    match error {
        PyTasksError::Spec(e) => Exit::message(format!("wasmplc-build: {e}")),
        PyTasksError::Syntax(e) => Exit::uncaught("SyntaxError", e),
        PyTasksError::Uncaught(e) => Exit::uncaught(&e.type_name, e.message),
        PyTasksError::Io(e) => Exit::uncaught(os_error_class(&e), e),
    }
}

fn spec_failure(error: gen_layout::SpecError) -> Exit {
    Exit::message(format!("wasmplc-build: {error}"))
}

fn objects_value(items: &[Object]) -> Value {
    Value::Array(items.iter().cloned().map(Value::Object).collect())
}

// ---- spec ------------------------------------------------------------------

/// The custom sections a module is written with beside its identity and
/// symbols (`write_output`'s keyword arguments).
struct Sections<'a> {
    /// `wasmplc.requires` (wasmplc-core spec/abi.md §4): what a runtime
    /// must run for this module, or None.
    requires: Option<&'a Value>,
    tasks: Option<&'a Value>,
    io: Option<&'a Value>,
    debug_files: Option<&'a [String]>,
    debug_kind: &'a str,
}

fn write_output(
    plain_wasm: &Path,
    identity: &Value,
    symbols: &Value,
    out: &Path,
    sections: Sections,
) -> Result<(), Exit> {
    let Sections {
        requires,
        tasks,
        io,
        debug_files,
        debug_kind,
    } = sections;
    if let Some(parent) = out.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|e| os_failure(&e, parent))?;
    }
    let wasm = std::fs::read(plain_wasm).map_err(|e| os_failure(&e, plain_wasm))?;
    let mut bytes =
        inject_identity_and_symbols(&wasm, identity, symbols, tasks, io, debug_files, debug_kind);
    if let Some(requires) = requires {
        bytes = wasmplc_modkit::wasm_sections::with_requires(&bytes, requires);
    }
    std::fs::write(out, bytes).map_err(|e| os_failure(&e, out))
}

fn file_size(path: &Path) -> Result<u64, Exit> {
    std::fs::metadata(path)
        .map(|m| m.len())
        .map_err(|e| os_failure(&e, path))
}

fn temp_dir(prefix: &str) -> Result<tempfile::TempDir, Exit> {
    tempfile::Builder::new()
        .prefix(prefix)
        .tempdir()
        .map_err(|e| Exit::uncaught(os_error_class(&e), e))
}

fn cmd_spec(args: &Args) -> Result<(), Exit> {
    let spec_path = args.spec.clone().expect("a required positional");
    let out = args.out.clone().expect("a required option");
    let text = read_text_or_traceback(&spec_path)?;
    let spec = python_json_loads(&text)
        .map_err(|e| Exit::message(format!("wasmplc-build: {}: {e}", path_text(&spec_path))))?;

    let tmp = temp_dir("wasmplc-toolchain-")?;
    let gen_dir = tmp.path().to_path_buf();
    let stats = gen_layout::generate(&spec, &gen_dir).map_err(|e| match e {
        gen_layout::GenerateError::Spec(e) => {
            Exit::message(format!("wasmplc-build: {}: {e}", path_text(&spec_path)))
        }
        gen_layout::GenerateError::Io(e) => Exit::uncaught(os_error_class(&e), e),
    })?;

    let mut sources = vec![gen_dir.join("process_image.c")];
    sources.extend(args.logic.iter().cloned());
    let plain_wasm = gen_dir.join("out.wasm");
    compile_wasm(
        &sources,
        std::slice::from_ref(&gen_dir),
        &plain_wasm,
        &CompileOptions::default(),
    )?;

    let identity = load_json_or_traceback(&gen_dir.join("identity.json"))?;
    let symbols = load_json_or_traceback(&gen_dir.join("symbols.json"))?;
    write_output(
        &plain_wasm,
        &identity,
        &symbols,
        &out,
        Sections {
            requires: None,
            tasks: None,
            io: None,
            debug_files: None,
            debug_kind: "py-debug",
        },
    )?;
    drop(tmp);

    let identity_text = |key: &str| python_str(identity.get(key).unwrap_or(&Value::Null));
    print(&format!(
        "wrote {} ({} bytes) - pi_size={} retain_size={} symbols={} identity={} {}",
        path_text(&out),
        file_size(&out)?,
        stats.pi_size,
        stats.retain_size,
        stats.symbol_count,
        identity_text("name"),
        identity_text("version")
    ));
    maybe_aot(args.aot, Some(&args.aot_target), &out)
}

fn load_json_or_traceback(path: &Path) -> Result<Value, Exit> {
    let text = read_text_or_traceback(path)?;
    python_json_loads(&text).map_err(|e| Exit::uncaught("json.decoder.JSONDecodeError", e))
}

// ---- the project file ------------------------------------------------------

/// The version the PROJECT carries (wasmplc.json `version`), or the
/// default. It is the user's number - Project settings edits it - and the
/// artifact's identity is where it has to end up, since that is what a
/// device reports as the running program.
fn project_version(config_path: Option<&Path>) -> String {
    let Some(path) = config_path else {
        return DEFAULT_VERSION.to_owned();
    };
    let Ok(doc) = load_json_file(path) else {
        return DEFAULT_VERSION.to_owned();
    };
    match doc.get("version") {
        Some(Value::String(v)) if !crate::project_io::python_strip(v).is_empty() => {
            crate::project_io::python_strip(v).to_owned()
        }
        _ => DEFAULT_VERSION.to_owned(),
    }
}

/// Load the structured task model for --config. Accepts a wasmplc.json (uses
/// its `config` key) or a bare config object. Returns None - meaning "legacy,
/// expect a CONFIGURATION in the source" - when no path is given or the file
/// carries no tasks, so the server can always pass wasmplc.json regardless of
/// whether the project has adopted the structured config yet.
fn load_config_model(config_path: Option<&Path>) -> Result<Option<Value>, Exit> {
    let Some(path) = config_path else {
        return Ok(None);
    };
    let doc = load_json_file(path).map_err(|e| {
        Exit::message(format!(
            "wasmplc-build: cannot read --config {}: {e}",
            path_text(path)
        ))
    })?;
    let model = match &doc {
        Value::Object(m) if m.contains_key("config") => m["config"].clone(),
        _ => doc.clone(),
    };
    match &model {
        Value::Object(m) if m.get("tasks").is_some_and(counts_as_true) => Ok(Some(model)),
        _ => Ok(None),
    }
}

static POU_DECL_RE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
    regex::Regex::new(r"(?mi)^[ \t]*PROGRAM[ \t]+(\w+)").expect("a valid pattern")
});

/// Fail with a clear message (not a raw compiler error) if a task instance
/// binds a PROGRAM no source file declares. IEC identifiers are
/// case-insensitive, so compare case-folded.
fn validate_pou_refs(source_text: &str, model: &Value) -> Result<(), Exit> {
    let declared: Vec<String> = POU_DECL_RE
        .captures_iter(source_text)
        .map(|m| m[1].to_uppercase())
        .collect();
    let instances = model
        .get("instances")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for inst in &instances {
        let pou = inst.get("pou").cloned().unwrap_or(Value::Null);
        if !counts_as_true(&pou) {
            continue;
        }
        let Some(pou_text) = pou.as_str() else {
            return Err(Exit::uncaught(
                "AttributeError",
                format!(
                    "'{}' object has no attribute 'upper'",
                    python_type_name(&pou)
                ),
            ));
        };
        if !declared.contains(&pou_text.to_uppercase()) {
            return Err(Exit::message(format!(
                "wasmplc-build: task instance {} references PROGRAM {}, which no source file declares",
                python_repr(inst.get("name").unwrap_or(&Value::Null)),
                str_repr(pou_text)
            )));
        }
    }
    Ok(())
}

/// What Python iterates in a JSON value: a list's items, a dict's keys, a
/// string's characters; anything else is the TypeError of a value that
/// is not iterable.
fn python_iterate(value: &Value, unpacking: bool) -> Result<Vec<Value>, String> {
    match value {
        Value::Array(items) => Ok(items.clone()),
        Value::Object(m) => Ok(m.keys().map(|k| Value::from(k.clone())).collect()),
        Value::String(s) => Ok(s.chars().map(|c| Value::from(c.to_string())).collect()),
        other if unpacking => Err(format!(
            "cannot unpack non-iterable {} object",
            python_type_name(other)
        )),
        other => Err(format!(
            "'{}' object is not iterable",
            python_type_name(other)
        )),
    }
}

/// `int(value)` for the source map, whose failures are caught.
fn source_map_int(value: &Value) -> Result<i64, String> {
    python_int_value(value).map_err(|e| {
        let text = e.message.unwrap_or_default();
        text.split_once(": ")
            .map_or(text.clone(), |(_, rest)| rest.to_owned())
    })
}

/// --source-map, or the source as one file under its own name.
fn source_map(args: &Args) -> Result<Vec<crate::iecf_module::DebugFile>, Exit> {
    let source = args.source.as_deref().expect("a required positional");
    let Some(path) = &args.source_map else {
        return Ok(vec![crate::iecf_module::DebugFile {
            name: file_name(source),
            first_line: 1,
            line_count: 1 << 30,
        }]);
    };
    let fail = |text: String| {
        Exit::message(format!(
            "wasmplc-build: cannot read --source-map {}: {text}",
            path_text(path)
        ))
    };
    let rows = load_json_file(path).map_err(|e| fail(e.to_string()))?;
    let mut out = Vec::new();
    for row in python_iterate(&rows, false).map_err(fail)? {
        let parts = python_iterate(&row, true).map_err(fail)?;
        if parts.len() < 3 {
            return Err(fail(format!(
                "not enough values to unpack (expected 3, got {})",
                parts.len()
            )));
        }
        if parts.len() > 3 {
            return Err(fail("too many values to unpack (expected 3)".to_owned()));
        }
        out.push(crate::iecf_module::DebugFile {
            name: python_str(&parts[0]),
            first_line: source_map_int(&parts[1]).map_err(fail)?,
            line_count: source_map_int(&parts[2]).map_err(fail)?,
        });
    }
    Ok(out)
}

// ---- toolchain, configuration ----------------------------------------------

/// What the configured compiler is and can do, as JSON - for the
/// server, which never imports the toolchain and must not decide
/// anything by a compiler's name (wasmplc-core/spec/abi.md §2b):
/// `{"compiler", "version", "st_breakpoints", "extensions"}`. Exits as a
/// build would when the compiler is not there, or an extension named is
/// not one it has.
fn cmd_toolchain(args: &Args) -> Result<(), Exit> {
    let compiler = Compiler::new(args)?;
    if let Compiler::Iecf(iecf) = &compiler {
        iecf.check_extensions()?;
    }
    let mut out = Map::new();
    out.insert("compiler".into(), Value::from(compiler.name()));
    out.insert("version".into(), Value::from(compiler.version()));
    // A debug build of a project with no Python task stops at its ST
    // statements (spec/debugging.md §2c).
    out.insert("st_breakpoints".into(), Value::from(compiler.steps_st()));
    // What its builds switch on, for a check to switch on too.
    out.insert(
        "extensions".into(),
        Value::Array(compiler.extensions().into_iter().map(Value::from).collect()),
    );
    // The compilers a browser checker must match, per language (the
    // wasmplc-live-check repository's `checker.identity`), each only when this
    // toolchain has it.
    out.insert("languages".into(), Value::Object(checker_identities(&compiler)));
    print(&dumps(&Value::Object(out)));
    Ok(())
}

/// `{compiler, version, commit?}` for each language this toolchain builds,
/// as the tool the build runs says it: what a checker in the browser is
/// compared with before its diagnostics are trusted (the version always,
/// the commit when both sides have one). A tool that is not here, or does
/// not say, leaves its language out.
fn checker_identities(compiler: &Compiler) -> Map<String, Value> {
    use std::time::Duration;
    let said = |program: &str, args: &[&str]| {
        compilers::run_with_timeout(program, args, Duration::from_secs(10))
            .filter(|(code, _, _)| *code == 0)
            .map(|(_, stdout, _)| stdout.trim().to_owned())
    };
    let identity = |name: &str, version: &str, commit: Option<&str>| {
        let mut one = Map::new();
        one.insert("compiler".into(), Value::from(name));
        one.insert("version".into(), Value::from(version));
        if let Some(commit) = commit.filter(|c| !c.is_empty() && *c != "unknown") {
            one.insert("commit".into(), Value::from(commit));
        }
        Value::Object(one)
    };
    let mut languages = Map::new();
    // Structured Text: iecf says `0.0.1+b82f0f1a1eb6`; matiec has no checker.
    if let Compiler::Iecf(_) = compiler {
        let version = compiler.version();
        if version != "unknown" {
            let (number, commit) = version.split_once('+').unwrap_or((&version, ""));
            languages.insert("st".into(), identity("iecf", number, Some(commit)));
        }
    }
    // MicroPython: `MicroPython v1.29.0-preview.673.g06bcfd5b74 on 2026-08-10; ...`
    let env = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
    let mpy_cross = env("WASMPLC_MPY_CROSS").or_else(|| {
        env("WASMPLC_MPY_DIR").map(|dir| format!("{dir}/mpy-cross/build/mpy-cross"))
    });
    if let Some(text) = mpy_cross.and_then(|bin| said(&bin, &["--version"])) {
        if let Some(tag) = text.split_whitespace().nth(1).and_then(|t| t.strip_prefix('v')) {
            let tag = tag.strip_suffix("-dirty").unwrap_or(tag);
            let (number, commit) = match tag.rsplit_once(".g") {
                Some((number, hash)) if hash.chars().all(|c| c.is_ascii_hexdigit()) => (number, Some(hash)),
                _ => (tag, None),
            };
            languages.insert("python".into(), identity("micropython", number, commit));
        }
    }
    // C: the zig the build compiles with (its checker is Aro, inside it).
    if let Some(version) = wasm_cc::zig_binary()
        .ok()
        .and_then(|zig| said(&zig.to_string_lossy(), &["version"]))
    {
        languages.insert("c".into(), identity("zig", &version, None));
    }
    languages
}

/// `aot`: the module compiled for `--aot-target` with wamrc, as a build's
/// `--aot` compiles it - the same function, so the two cannot differ.
fn cmd_aot(args: &Args) -> Result<(), Exit> {
    let wasm = args.wasm.as_deref().expect("argparse requires the module");
    let out = args.out.as_deref().expect("argparse requires -o");
    if !wasm.is_file() {
        return Err(Exit::message(format!(
            "wasmplc-build: {} is not a file",
            path_text(wasm)
        )));
    }
    if aot_compile(wasm, out, &args.aot_target, false, args.wamrc.as_deref())? {
        print(&format!("wrote {} (AOT via wamrc)", path_text(out)));
        Ok(())
    } else {
        Err(Exit::message(
            "wasmplc-build: no wamrc found - pass --wamrc, set WASMPLC_WAMRC_BIN \
             or put it on PATH (an external, like matiec)",
        ))
    }
}

/// `aot-targets`: the AOT targets, in the table's order, as JSON.
fn cmd_aot_targets() -> Result<(), Exit> {
    let targets: Vec<Value> = AOT_TARGETS
        .iter()
        .map(|target| {
            let mut out = Map::new();
            out.insert("name".into(), Value::from(target.name));
            out.insert(
                "args".into(),
                Value::Array(target.args.iter().map(|a| Value::from(*a)).collect()),
            );
            out.insert("note".into(), Value::from(target.note));
            out.insert("arch".into(), target.arch.map_or(Value::Null, Value::from));
            out.insert(
                "icache_bytes".into(),
                target.icache_bytes.map_or(Value::Null, Value::from),
            );
            out.insert(
                "floats".into(),
                target.floats.map_or(Value::Null, |floats| {
                    serde_json::json!({"hard_abi": floats.hard_abi, "uses_fpu": floats.uses_fpu})
                }),
            );
            out.insert(
                "doubles_only".into(),
                target.doubles_only.map_or(Value::Null, Value::from),
            );
            Value::Object(out)
        })
        .collect();
    print(&dumps(&Value::Array(targets)));
    Ok(())
}

/// The CONFIGURATION the front of `cmd_st` generates, as a text of
/// its own: the task model's tasks and programs, with the I/O channels
/// and globals.gvl's globals in it. Printed as JSON -
/// `{"text", "globals_lines": [first, count]}`, `text` null for a
/// project with no task model, whose CONFIGURATION is in its source.
///
/// For a check that reads the project's files as they are and this one
/// beside them - the Workbench's, while typing (wasmplc-core/spec/abi-revision.md
/// §11, step 6) - so the POUs are not here, and nothing is spliced into
/// them: such a check lets a POU use a global undeclared (iecf's
/// `implicit-externals`). The same functions as the build's front, so
/// the two cannot generate differently.
fn cmd_configuration(args: &Args) -> Result<(), Exit> {
    let io_map = match &args.io_map {
        Some(path) => Some(parse_io_map(&read_text_or_traceback(path)?).map_err(spec_failure)?),
        None => None,
    };
    let globals_text = match &args.globals {
        Some(path) => read_text_or_traceback(path)?,
        None => String::new(),
    };
    let gvl_globals = if globals_text.is_empty() {
        Vec::new()
    } else {
        parse_globals(&globals_text, GLOBALS_FILE_NAME).map_err(spec_failure)?
    };
    let io_tags = io_map.as_ref().map(io_globals).unwrap_or_default();
    check_names(&gvl_globals, &io_tags).map_err(spec_failure)?;
    let Some(config_model) = load_config_model(args.config.as_deref())? else {
        print(r#"{"text": null, "globals_lines": [0, 0]}"#);
        return Ok(());
    };
    // A Python task is not IEC's to check: out of the model, as the
    // build takes it out (its file's stem is its POU).
    let py_names: Vec<PathBuf> = args.py_name.iter().map(|n| pure_path_buf(n)).collect();
    let (config_model, _) =
        py_tasks::partition_config(&config_model, &py_names).map_err(py_failure)?;
    let model_map = config_model.as_object().cloned().unwrap_or_default();
    let mut text = generate_configuration(&model_map)
        .map_err(|e| Exit::message(format!("wasmplc-build: {e}")))?;
    let mut globals_lines = (0usize, 0usize);
    if !gvl_globals.is_empty() {
        let (spliced, first, count) = splice_globals(&text, &globals_text).map_err(spec_failure)?;
        text = spliced;
        globals_lines = (first, count);
    }
    if let Some(map) = &io_map {
        if map.get("channels").is_some_and(counts_as_true) {
            text = splice_global_block(&text, map).map_err(spec_failure)?;
        }
    }
    let mut out = Map::new();
    out.insert("text".into(), Value::from(text));
    out.insert(
        "globals_lines".into(),
        Value::Array(vec![
            Value::from(globals_lines.0),
            Value::from(globals_lines.1),
        ]),
    );
    print(&dumps(&Value::Object(out)));
    Ok(())
}

// ---- st --------------------------------------------------------------------

/// The MicroPython externals, matiec-pattern: a checkout with a built
/// mpy-cross (WASMPLC_MPY_DIR, or WASMPLC_MPY_CROSS directly) and the
/// embed source tree generated with the production config
/// (wasmplc-toolchain/wasmplc-build/mpy/micropython_embed by default - `make -C wasmplc-toolchain/wasmplc-build/mpy
/// MPY_DIR=...` generates it, one-time setup like building matiec).
/// debug=true selects the DEBUG tree (settrace hooks compiled in,
/// wasmplc-toolchain/wasmplc-build/mpy/debug/) - the qstr tables depend on the config, so the
/// two trees are never interchangeable.
pub fn resolve_mpy(debug: bool) -> Result<(PathBuf, PathBuf), Exit> {
    let env = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
    let mpy_cross = match env("WASMPLC_MPY_CROSS") {
        Some(named) => PathBuf::from(named),
        None => {
            let Some(mpy_dir) = env("WASMPLC_MPY_DIR") else {
                return Err(Exit::message(
                    "wasmplc-build: Python tasks need mpy-cross - set WASMPLC_MPY_DIR \
                     to a MicroPython checkout with mpy-cross built (`make -C \
                     mpy-cross`), or WASMPLC_MPY_CROSS to the binary \
                     (wasmplc-toolchain/wasmplc-build/README.md)",
                ));
            };
            Path::new(&mpy_dir)
                .join("mpy-cross")
                .join("build")
                .join("mpy-cross")
        }
    };
    if !mpy_cross.exists() {
        return Err(Exit::message(format!(
            "wasmplc-build: mpy-cross not found at {} - build it with `make -C mpy-cross`",
            path_text(&mpy_cross)
        )));
    }

    let (embed_dir, make_hint) = if debug {
        (
            env("WASMPLC_MPY_EMBED_DEBUG_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|| {
                    toolchain_dir()
                        .join("mpy")
                        .join("debug")
                        .join("micropython_embed")
                }),
            "`make -C wasmplc-toolchain/wasmplc-build/mpy/debug MPY_DIR=/path/to/micropython`",
        )
    } else {
        (
            env("WASMPLC_MPY_EMBED_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|| toolchain_dir().join("mpy").join("micropython_embed")),
            "`make -C wasmplc-toolchain/wasmplc-build/mpy MPY_DIR=/path/to/micropython`",
        )
    };
    if !embed_dir.join("py").is_dir() {
        return Err(Exit::message(format!(
            "wasmplc-build: MicroPython embed sources not found at {} - \
             generate them once with {make_hint} \
             (or set the WASMPLC_MPY_EMBED*_DIR env var)",
            path_text(&embed_dir)
        )));
    }
    Ok((mpy_cross, embed_dir))
}

/// Binaryen's wasm-opt: WASMPLC_WASM_OPT, else the one on PATH.
fn find_wasm_opt() -> Result<String, Exit> {
    let wasm_opt = std::env::var("WASMPLC_WASM_OPT")
        .ok()
        .filter(|w| !w.is_empty())
        .or_else(|| which("wasm-opt").map(|p| path_text(&p)));
    let Some(wasm_opt) = wasm_opt else {
        return Err(Exit::message(
            "wasmplc-build: Python tasks need Binaryen's wasm-opt - `npm install \
             binaryen` and set WASMPLC_WASM_OPT to node_modules/binaryen/bin/\
             wasm-opt, or put wasm-opt on PATH",
        ));
    };
    Ok(wasm_opt)
}

/// The wasm-opt features every pass enables. NOT --enable-bulk-memory-opt:
/// that feature flag only exists in newer binaryen (Debian's 120 rejects
/// it as an unknown option, found deploying to a Pi), and
/// --enable-bulk-memory alone satisfies every version tested (120 apt,
/// 131 npm) - the narrower flag was never needed.
const WASM_OPT_FEATURES: &[&str] = &[
    "--enable-bulk-memory",
    "--enable-nontrapping-float-to-int",
    "--enable-sign-ext",
];

/// After wasm-opt: a Python VM's hot functions, found by name and kept as
/// indices for wamrc (hot_funcs.rs); then the names go, as -Os would have
/// dropped them (the pass ran with -g to keep them for this step; the
/// code is the same either way, checked byte for byte).
fn mark_hot(out: &Path, hot: &[&str]) -> Result<(), Exit> {
    let module = std::fs::read(out).map_err(|e| os_failure(&e, out))?;
    std::fs::write(out, hot_funcs::mark_hot_and_strip_names(&module, hot))
        .map_err(|e| os_failure(&e, out))
}

/// The pass of a module that raises wasm exceptions - one with Python
/// tasks, whose VM's setjmp/longjmp they are (wasm_eh.rs), or a debug
/// build, whose debugger stops by one (mpy/eh/wasm_eh_setjmp.c): wasm-opt
/// -Os with the exception instructions kept. `hot` names the functions
/// placed together for wamrc (hot_funcs.rs).
fn wasm_eh_pass(
    plain_wasm: &Path,
    out: &Path,
    hot: &[&str],
    form: wasm_eh::ExceptionForm,
) -> Result<(), Exit> {
    let wasm_opt = find_wasm_opt()?;
    print_flush("wasm-opt: optimize (setjmp/longjmp as wasm exceptions) …");
    let mut argv: Vec<String> = vec![wasm_opt.clone(), "--strip-dwarf".into()];
    argv.extend(WASM_OPT_FEATURES.iter().map(|f| (*f).to_owned()));
    argv.extend(form.wasm_opt_features().iter().map(|f| (*f).to_owned()));
    argv.extend([
        "-Os".into(),
        // ONE DATA SEGMENT, NOT ONE PER RUN BETWEEN ZEROS: -Os's
        // memory-packing splits the data around every run of zeros, to save
        // the zeros' bytes in the file, and WAMR keeps a record of about 40
        // bytes in RAM for each segment. A MicroPython program had 164 of
        // them, 6.5 KB of the loader's 23.4 KB on a Pico; without the pass it
        // has one, a file 457 bytes longer, and the same outputs (2026-12-21).
        // --skip-pass is in binaryen from 112 (Debian's is 120).
        "--skip-pass=memory-packing".into(),
        "-g".into(),
        path_text(plain_wasm),
        "-o".into(),
        path_text(out),
    ]);
    python_behaviour::run_checked(&argv, None)?;
    heap_bounds_for(&wasm_opt, out, form)?;
    python_heap_end(out)?;
    mark_hot(out, hot)
}

/// A PYTHON PROGRAM'S MEMORY ENDS WHERE ITS HEAP DOES (py_tasks.rs, the
/// heap's words): the heap starts at the linker's `__heap_base`, which the
/// linker sized the memory to, so the exported `__heap_base` global - where
/// WAMR ends a memory it shrinks, and places a runtime's app heap - and the
/// memory's initial pages are moved past it, as a deploy moves them again
/// (wasmplc_modkit::py_heap). A module without the words is left alone.
fn python_heap_end(module: &Path) -> Result<(), Exit> {
    let bytes = std::fs::read(module).map_err(|e| os_failure(&e, module))?;
    let Some(heap) = wasmplc_modkit::py_heap::py_heap(&bytes) else {
        return Ok(());
    };
    let set = wasmplc_modkit::py_heap::set_py_heap(&bytes, heap.bytes)
        .map_err(|why| Exit::message(format!("the Python heap: {why}")))?;
    std::fs::write(module, set).map_err(|e| os_failure(&e, module))
}

/// THE HEAP BOUNDS ONLY WHERE NOTHING ALLOCATES PAST THEM (compile.rs,
/// HEAP_BOUNDS_EXPORTS). A runtime that asks WAMR for an app heap (the Linux
/// runtime's 16 KB) gets it placed at an exported `__heap_base` - where
/// wasi-libc's malloc starts its own. Both are only ever in a module that
/// grows its memory (malloc's sbrk; the debugger's snapshot,
/// mpy/eh/wasm_eh_setjmp.c), which WAMR does not shrink anyway, so there the
/// two exports go again and the module is as it was. The modules that come
/// here are the only ones that link a C library or the debugger; an ST
/// module is linked without one (-nostdlib).
fn heap_bounds_for(
    wasm_opt: &str,
    module: &Path,
    form: wasm_eh::ExceptionForm,
) -> Result<(), Exit> {
    let metrics = wasmplc_modkit::process::Command::new(wasm_opt)
        .args(WASM_OPT_FEATURES)
        .args(form.wasm_opt_features())
        .args([
            "--metrics",
            "-o",
            "/dev/null",
        ])
        .arg(module)
        .output()
        .map_err(|e| Exit::message(format!("wasmplc-build: wasm-opt --metrics: {e}")))?;
    let text = String::from_utf8_lossy(&metrics.stdout);
    if !metrics.status.success() {
        return Err(Exit::message(format!(
            "wasmplc-build: wasm-opt --metrics failed (exit {:?})",
            metrics.status.code()
        )));
    }
    if !text
        .lines()
        .any(|l| l.trim_start().starts_with("MemoryGrow"))
    {
        return Ok(());
    }
    let mut argv: Vec<String> = vec![wasm_opt.to_owned()];
    argv.extend(WASM_OPT_FEATURES.iter().map(|f| (*f).to_owned()));
    argv.extend(form.wasm_opt_features().iter().map(|f| (*f).to_owned()));
    argv.extend([
        "--remove-exports".into(),
        "--pass-arg=remove-exports@__heap_base,__data_end".into(),
        "-g".into(),
        path_text(module),
        "-o".into(),
        path_text(module),
    ]);
    python_behaviour::run_checked(&argv, None)
}

/// ST source to a module, in three parts (wasmplc-core/spec/abi-revision.md §11):
///
/// - the FRONT, shared: the project made one IEC text - the task model's
///   CONFIGURATION generated, the globals and the I/O channels spliced
///   in, the Python tasks set apart - and checked for what no compiler
///   is needed to refuse;
/// - a compiler's MIDDLE ([`Compiler`]): that text to C, and what the
///   module's sections say about it ([`Compiled`]);
/// - the BACK, shared: the C to wasm32, and the sections written.
///
/// The Python tasks' bridge sits in the back. Its time base - the tick
/// and each Python task's divisor of it - is the compiler's to give
/// (`time_base`): matiec's is read out of its C, iecf's is the glue's
/// own tick (wasmplc-toolchain/wasmplc-build/IECF.md, "Python tasks").
fn cmd_st(args: &Args) -> Result<(), Exit> {
    let source = args.source.clone().expect("a required positional");
    let out = args.out.clone().expect("a required option");
    // Before anything else: a compiler that is not there is the first
    // thing wrong.
    let mut compiler = Compiler::new(args)?;

    // I/O topology (wasmplc-core/spec/abi.md §5b): io_map.json is the source of truth;
    // its VAR_GLOBAL channel declarations are generated and spliced into a
    // temporary copy of the source here, never stored in the project. The
    // matching VAR_EXTERNAL blocks are auto-injected per POU too
    // (splice_external_blocks, spec/io-tags.md), so user code references a
    // tag without declaring it -- the vendor "declare once" experience.
    let io_map = match &args.io_map {
        Some(path) => Some(parse_io_map(&read_text_or_traceback(path)?).map_err(spec_failure)?),
        None => None,
    };

    // Plain globals (globals.gvl, CODESYS's GVL - spec/io-tags.md §7):
    // VAR_GLOBAL blocks the build puts into the CONFIGURATION, with the
    // same per-POU VAR_EXTERNAL injection the I/O tags get. Read and
    // checked here, before anything compiles, so a mistake in the file is
    // reported on the file's own line.
    let mut globals_text = String::new();
    let mut gvl_globals = Vec::new();
    if let Some(path) = &args.globals {
        globals_text = read_text_or_traceback(path)?;
        gvl_globals = parse_globals(&globals_text, GLOBALS_FILE_NAME).map_err(spec_failure)?;
        let io_tags = io_map.as_ref().map(io_globals).unwrap_or_default();
        check_names(&gvl_globals, &io_tags).map_err(spec_failure)?;
    }

    // Structured task model (spec/task-config.md): when present, the
    // CONFIGURATION block is generated from it and appended after the user's
    // POUs - the project's .st then holds POUs only, like CODESYS/Beremiz.
    // None means legacy: the source is expected to carry its own CONFIGURATION.
    let mut config_model = load_config_model(args.config.as_deref())?;
    let project_version = project_version(args.config.as_deref());

    // The PREVENTION tier (loop_check): the watchdog and the overrun
    // fault act after a device has stopped scanning; this refuses the
    // obvious cases before it ships. Run before anything is compiled, so a
    // refusal costs no compiler run and reads as the first thing wrong.
    //
    // This is the CLI path, where `source` is the file the user wrote and
    // its line numbers are theirs. The build SERVICE checks earlier, on
    // the request's own files, because it concatenates a project into one
    // project.st before calling this - and "project.st:214" would be a
    // line number nobody can act on (the server's builds).
    check_loops(args, project_strict_loops(args.config.as_deref())?)?;
    // The form of wasm exceptions a module with Python tasks, or a debug
    // build, raises them in (wasm_eh.rs): the flag's, else the project's,
    // else the new one.
    let exceptions = exception_form(args)?;

    // Python soft tasks (spec/languages.md §4): each --py file is a task
    // body scheduled by the structured config (its instance `pou` names
    // the file). Partitioned out BEFORE the CONFIGURATION is generated -
    // the compiler never sees a Python task; the generated glue dispatches
    // it on the compiler's own tick.
    let py_files: Vec<PathBuf> = args.py.iter().map(|p| resolve(p)).collect();
    let mut py_task_list: Vec<py_tasks::PyTask> = Vec::new();
    let mut py_libs: Vec<PathBuf> = Vec::new();
    let mut py_retain_fields: Vec<py_tasks::RetainField> = Vec::new();
    if !py_files.is_empty() {
        for f in &py_files {
            if !f.exists() {
                return Err(Exit::message(format!(
                    "wasmplc-build: Python task file not found: {}",
                    path_text(f)
                )));
            }
        }
        let Some(model) = config_model.clone() else {
            return Err(Exit::message(
                "wasmplc-build: Python tasks need the structured task config - \
                 pass --config with a wasmplc.json whose config schedules them \
                 (spec/task-config.md)",
            ));
        };
        let (model, tasks) = py_tasks::partition_config(&model, &py_files).map_err(py_failure)?;
        config_model = Some(model.clone());
        py_task_list = tasks;
        // What is left over is one of two different things
        // (spec/libraries.md §1), and the file's own content says
        // which: a LIBRARY (no top-level scan()) is built and never
        // scheduled - that is what it is for - while a TASK nobody
        // schedules is excluded and warned about by name, since the
        // other way to arrive there is a typo in an instance's `pou`
        // and silently never running is the worse failure.
        let scheduled: Vec<&PathBuf> = py_task_list.iter().map(|t| &t.file).collect();
        let mut unparsed: Vec<(PathBuf, PyTasksError)> = Vec::new();
        for f in &py_files {
            if scheduled.contains(&f) {
                continue;
            }
            let has_scan = match py_tasks::declares_scan(f) {
                Ok(has) => has,
                Err(e @ PyTasksError::Spec(_)) => {
                    // Which of the two it is cannot be known without
                    // parsing it - decided below, by whether anything in
                    // the program imports it.
                    unparsed.push((f.clone(), e));
                    continue;
                }
                Err(e) => return Err(py_failure(e)),
            };
            if has_scan {
                eprint(&format!(
                    "wasmplc-build: warning: {} defines scan() but has no task \
                     instance - not part of this program. Give a task instance the \
                     pou {} to schedule it.",
                    file_name(f),
                    str_repr(&stem(f))
                ));
            } else {
                py_libs.push(f.clone());
            }
        }
        if !unparsed.is_empty() {
            // A file that does not PARSE is neither a task nor a
            // library until something claims it. If any file in the
            // program imports it, it IS a library and its syntax error
            // is this build's problem - the alternative is an
            // ImportError at activation, on a device. If nothing
            // imports it, it keeps the standing an unscheduled `.py`
            // has always had: left out, warned about by name, unable
            // to break a program it is not part of.
            let mut imported = std::collections::BTreeSet::new();
            for f in py_task_list.iter().map(|t| &t.file).chain(py_libs.iter()) {
                imported.extend(py_tasks::imported_modules(f).map_err(py_failure)?);
            }
            for (f, e) in unparsed {
                if imported.contains(&stem(&f)) {
                    return Err(py_failure(e));
                }
                eprint(&format!(
                    "wasmplc-build: warning: {} is not valid Python ({e}) and \
                     nothing imports it - not part of this program.",
                    file_name(&f)
                ));
            }
        }
        // Libraries need a Python task to import them; without one the
        // bridge is never generated and they would silently ship
        // nowhere. Say so instead.
        if !py_libs.is_empty() && py_task_list.is_empty() {
            let names: Vec<String> = py_libs.iter().map(|f| file_name(f)).collect();
            eprint(&format!(
                "wasmplc-build: warning: {} define no scan() and no Python task imports them - not part of \
                 this program.",
                names.join(", ")
            ));
            py_libs.clear();
        }
        // Execution order is decided HERE, not by trial at runtime: a
        // module must be in sys.modules before another module's body
        // imports it, and a cycle is named at build time rather than
        // discovered on the device.
        py_libs = py_tasks::order_libraries(&py_libs).map_err(py_failure)?;
        for f in &py_libs {
            py_tasks::check_library_contract(f).map_err(py_failure)?;
            for warning in py_tasks::lint_missing_globals(f).map_err(py_failure)? {
                eprint(&format!("wasmplc-build: warning: {warning}"));
            }
        }
        // A library nothing imports is dead weight the artifact carries
        // anyway: bytecode, a module executed at VM init, a slot in the
        // debug file table. Cheap to say, since the import graph is
        // already built for the ordering above.
        let mut wanted = std::collections::BTreeSet::new();
        for f in py_task_list.iter().map(|t| &t.file).chain(py_libs.iter()) {
            wanted.extend(
                py_tasks::imported_modules(f)
                    .map_err(py_failure)?
                    .into_iter()
                    .map(|n| n.to_lowercase()),
            );
        }
        for f in &py_libs {
            if !wanted.contains(&stem(f).to_lowercase()) {
                eprint(&format!(
                    "wasmplc-build: warning: nothing imports {} - it is built \
                     into the program and never used.",
                    file_name(f)
                ));
            }
        }
        // Only what actually ships is validated: a file left out has no
        // say in whether this program builds.
        for t in &py_task_list {
            py_tasks::check_scan_contract(&t.file).map_err(py_failure)?;
            for warning in py_tasks::lint_missing_globals(&t.file).map_err(py_failure)? {
                eprint(&format!("wasmplc-build: warning: {warning}"));
            }
        }
        // RETAIN declarations (literal dicts, parsed off the tree) become
        // retain-region fields appended after the ST ones - same
        // layout pass, instance-scoped paths, so migration by
        // path+type carries them like any retained variable.
        let key = |k: &str| {
            model
                .get(k)
                .map(python_str)
                .ok_or_else(|| Exit::uncaught("KeyError", str_repr(k)))
        };
        py_retain_fields =
            py_tasks::collect_retain_fields(&py_task_list, &key("name")?, &key("resource")?)
                .map_err(py_failure)?;
    }

    let tmp = temp_dir("wasmplc-toolchain-st-")?;
    let gen_dir = tmp.path().to_path_buf();
    let mut source_text = read_text_or_traceback(&source)?;

    // A Python-only project (every instance was a Python task): matiec's
    // grammar demands one PROGRAM per RESOURCE, so a reserved, invisible
    // idle rides the slowest Python task - filtered out of metadata,
    // instrumentation and symbols downstream. The Python tasks
    // themselves stay declared in the CONFIGURATION, which is what
    // makes matiec's tick their time base.
    if let Some(Value::Object(model)) = &mut config_model {
        if !py_task_list.is_empty()
            && !model.get("instances").is_some_and(counts_as_true)
            && compiler.needs_a_program()
        {
            source_text = format!(
                "{}\n{}",
                python_rstrip(&source_text),
                py_tasks::idle_pou_text()
            );
            let mut slowest = &py_task_list[0];
            for t in &py_task_list {
                if t.interval_us > slowest.interval_us {
                    slowest = t;
                }
            }
            let mut idle = Map::new();
            idle.insert("name".into(), Value::from(PY_IDLE_INSTANCE));
            idle.insert("pou".into(), Value::from(PY_IDLE_POU));
            idle.insert("task".into(), Value::from(slowest.task.clone()));
            model.insert("instances".into(), Value::Array(vec![Value::Object(idle)]));
        }
    }

    if let Some(model) = &config_model {
        validate_pou_refs(&source_text, model)?;
        let config_block = generate_configuration(model.as_object().expect("a dict model"))
            .map_err(|e| {
                Exit::message(format!("wasmplc-build: invalid task configuration: {e}"))
            })?;
        // After the POUs - matiec is single-pass and the CONFIGURATION
        // references POU types declared above it.
        source_text = format!("{}\n\n{config_block}", python_rstrip(&source_text));
    }

    let wired_io = io_map
        .as_ref()
        .filter(|m| m.get("channels").is_some_and(counts_as_true));
    let has_globals = !gvl_globals.is_empty();
    let mut source_path = resolve(&source);
    // Where globals.gvl's lines landed in the temp source (first line,
    // line count) - (0, 0) when it was not spliced.
    let mut globals_lines = (0usize, 0usize);
    if config_model.is_some() || wired_io.is_some() || has_globals {
        // Both kinds of global go into the CONFIGURATION (generated
        // or hand-written). globals.gvl first: it goes on the lines
        // AFTER the `CONFIGURATION <name>` line, which the I/O block
        // then extends in place - the other order would leave no
        // bare CONFIGURATION line for this one to find.
        if has_globals {
            let (spliced, first, count) =
                splice_globals(&source_text, &globals_text).map_err(spec_failure)?;
            source_text = spliced;
            globals_lines = (first, count);
        }
        if let Some(map) = wired_io {
            source_text = splice_global_block(&source_text, map).map_err(spec_failure)?;
        }
        let mut all_globals = wired_io.map(io_globals).unwrap_or_default();
        all_globals.extend(gvl_globals.iter().cloned());
        source_text = splice_external_blocks(&source_text, &all_globals).map_err(spec_failure)?;
        source_path = gen_dir.join("project_gen.st");
        std::fs::write(&source_path, &source_text).map_err(|e| os_failure(&e, &source_path))?;
    }
    // ST's statements stop in a debug build by a compiler with a hook
    // before each statement - beside Python's, in a project with
    // Python tasks (wasmplc-core/spec/abi.md §2b: one debugger in a module).
    let st_debug = args.py_debug && compiler.steps_st();
    if st_debug && args.aot {
        return Err(Exit::message(
            "wasmplc-build: a debug build cannot be combined with --aot",
        ));
    }
    let front = Front {
        source: source.clone(),
        source_path,
        gen_dir: gen_dir.clone(),
        globals_file: args.globals.clone(),
        globals_lines,
        config_model: config_model.clone(),
        py_retain_fields: py_retain_fields.clone(),
        py_task_names: py_task_list.iter().map(|t| t.task.clone()).collect(),
        st_debug,
        exceptions,
        source_map: source_map(args)?,
    };
    let compiled = compiler.middle(&front)?;
    let mut tasks = compiled.tasks.clone();
    let pi_symbols = &compiled.pi_symbols;
    let retain_symbols = &compiled.retain_symbols;
    // PER-TASK DEADLINES. --watchdog-us is one number for a device
    // that may run a 1 ms task beside a 100 ms one, so a deadline
    // loose enough for the slow one is useless for the fast one
    // (wasmplc-runtime-linux/spec/supervision.md §2). Declared per task in wasmplc.json and
    // carried in wasmplc.tasks; matiec upper-cases task names, so the
    // join is case-insensitive.
    if let Some(model) = config_model.as_ref().filter(|m| counts_as_true(m)) {
        let mut declared: BTreeMap<String, Value> = BTreeMap::new();
        for t in model
            .get("tasks")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
        {
            let name = t.get("name").cloned().unwrap_or_else(|| Value::from(""));
            declared.insert(
                python_str(&name).to_uppercase(),
                t.get("watchdog_us").cloned().unwrap_or(Value::Null),
            );
        }
        for t in &mut tasks {
            let name = python_str(t.get("name").unwrap_or(&Value::Null)).to_uppercase();
            if let Some(wd) = declared.get(&name).filter(|wd| counts_as_true(wd)) {
                t.insert("watchdog_us".into(), Value::from(python_int_value(wd)?));
            }
        }
    }

    let mut py_meta: Vec<Object> = Vec::new();
    let mut py_sources: Vec<PathBuf> = Vec::new();
    let mut py_includes: Vec<PathBuf> = Vec::new();
    let mut py_cflags: Vec<String> = Vec::new();
    let mut py_private_flags: BTreeMap<PathBuf, Vec<String>> = BTreeMap::new();
    let mut py_reusable: Vec<PathBuf> = Vec::new();
    let py_debug = !py_task_list.is_empty() && args.py_debug;
    if py_debug && args.aot {
        // A debug artifact never reaches a device, and wamrc would drop
        // the wasmplc.debug marker unless listed - refuse the nonsense
        // combination instead of shipping an unmarked debug AOT.
        return Err(Exit::message(
            "wasmplc-build: --py-debug is simulator-only; it cannot be combined with --aot",
        ));
    }
    if py_debug && py_task_list.len() + py_libs.len() > 16 {
        // scan_engine's slot carries debug_files[16] and would TRUNCATE
        // the rest, silently mapping breakpoints to the wrong file.
        // Refuse the build instead of shipping a debugger that lies.
        return Err(Exit::message(format!(
            "wasmplc-build: --py-debug supports 16 .py files, this project has \
             {} ({} task(s), {} library file(s)) - the runtime's breakpoint file \
             table is 16 entries, so a larger debug build would map \
             breakpoints to the wrong file",
            py_task_list.len() + py_libs.len(),
            py_task_list.len(),
            py_libs.len()
        )));
    }
    if !py_task_list.is_empty() {
        let (mpy_cross, embed_dir) = resolve_mpy(py_debug)?;
        // An import is resolved inside the module or not at all - there
        // is no filesystem and no path to search - so an import that
        // names nothing is an ImportError at ACTIVATION. Everything
        // needed to say so is here, and the device is the wrong place
        // to find out. The runtime's own module list is read from the
        // embed tree this build compiles, never guessed; when it cannot
        // be read the check is skipped out loud rather than refusing
        // imports it cannot judge.
        let vm = py_tasks::vm_modules(&embed_dir);
        if vm.is_none() {
            eprint(&format!(
                "wasmplc-build: warning: {}/genhdr/moduledefs.h is missing - \
                 skipping the import check; an unresolvable import will fault at \
                 activation instead of failing here.",
                path_text(&embed_dir)
            ));
        }
        // Before anything is announced or frozen: an unresolvable
        // import makes the rest of this pointless.
        if let Some(vm) = &vm {
            let files: Vec<PathBuf> = py_task_list
                .iter()
                .map(|t| t.file.clone())
                .chain(py_libs.iter().cloned())
                .collect();
            let lib_stems = py_libs.iter().map(|f| stem(f)).collect();
            py_tasks::check_imports(&files, &lib_stems, vm).map_err(py_failure)?;
        }
        print_flush(&format!(
            "mpy-cross: freezing {} Python task file(s){} …",
            py_task_list.len(),
            if py_libs.is_empty() {
                String::new()
            } else {
                format!(" and {} library file(s)", py_libs.len())
            }
        ));
        let mut blobs = Vec::new();
        for t in &py_task_list {
            let out_mpy = gen_dir.join(format!("{}.mpy", stem(&t.file)));
            blobs.push(py_tasks::run_mpy_cross(&mpy_cross, &t.file, &out_mpy).map_err(py_failure)?);
        }
        let mut lib_blobs = Vec::new();
        for f in &py_libs {
            let out_mpy = gen_dir.join(format!("{}.mpy", stem(f)));
            lib_blobs.push(py_tasks::run_mpy_cross(&mpy_cross, f, &out_mpy).map_err(py_failure)?);
        }
        let mut retain_bindings = Vec::new();
        for f in &py_retain_fields {
            let symbol = retain_symbols
                .iter()
                .rev()
                .find(|s| s.get("path").and_then(Value::as_str) == Some(f.path.as_str()))
                .ok_or_else(|| Exit::uncaught("KeyError", str_repr(&f.path)))?;
            retain_bindings.push(py_tasks::RetainBinding {
                key: f.key.clone(),
                iec_type: f.iec_type.clone(),
                default: f.default.clone(),
                offset: symbol.get("offset").map_or(Ok(0), python_int_value)?,
            });
        }
        // The compiler owns the time base: matiec's common tick is the GCD
        // of every declared interval (Python tasks are declared to it as
        // programless TASKs), and each Python task's divisor is read back
        // from its own gating assignment.
        let (tick_us, divisors) = compiler
            .time_base(&gen_dir)
            .map_err(compilers::layout_failure)?;
        let libs: Vec<py_tasks::PyLib> = py_libs
            .iter()
            .map(|f| py_tasks::PyLib {
                module: stem(f),
                file: f.clone(),
            })
            .collect();
        let options = py_tasks::BridgeOptions {
            heap_kb: args.py_heap_kb,
            retain_bindings: &retain_bindings,
            gate_divisors: &divisors,
            py_libs: &libs,
            lib_blobs: &lib_blobs,
        };
        let (meta, py_skipped) = py_tasks::generate_py_bridge(
            &gen_dir,
            &py_task_list,
            &blobs,
            pi_symbols,
            tick_us,
            tasks.len(),
            &options,
        )
        .map_err(py_failure)?;
        py_meta = meta
            .iter()
            .map(|m| {
                let mut row = Map::new();
                row.insert("name".into(), Value::from(m.name.clone()));
                row.insert("interval_us".into(), Value::from(m.interval_us));
                row.insert("divisor".into(), Value::from(m.divisor));
                row
            })
            .collect();
        if !py_skipped.is_empty() {
            eprint(&format!(
                "wasmplc-build: warning: not exposed to Python (ambiguous or \
                 unsupported): {} - an io.<name> binding needs a unique tag across the process image.",
                py_skipped.join(", ")
            ));
        }
        let mpy_dir = toolchain_dir().join("mpy");
        // MicroPython's setjmp/longjmp as wasm exceptions (wasm_eh.rs,
        // PYTHON.md §2a): LLVM's lowering, and its runtime here.
        py_sources = vec![
            gen_dir.join("py_bridge.c"),
            mpy_dir.join("eh").join("wasm_eh_setjmp.c"),
            mpy_dir.join("eh").join("wasm_eh_sjlj.c"),
        ];
        py_sources.push(mpy_dir.join("wasmplc_hal.c"));
        py_sources.extend(
            rglob_suffix(&embed_dir, ".c")
                .into_iter()
                .filter(|p| file_name(p) != "mphalport.c"),
        );
        // Not in a debug build: the split refuses settrace, and a debug
        // build is not measured.
        if !py_debug {
            // The bytecode loop split from its setjmp (wasm_eh::split_vm),
            // written beside the build's other generated C.
            let vm = embed_dir.join("py").join("vm.c");
            let text = std::fs::read_to_string(&vm).map_err(|e| os_failure(&e, &vm))?;
            let split = wasm_eh::split_vm(&text).map_err(|why| {
                Exit::message(format!(
                    "wasmplc-build: cannot split {} ({why}) - a MicroPython \
                     this build does not know",
                    path_text(&vm)
                ))
            })?;
            let split_path = gen_dir.join("py_vm_split.c");
            std::fs::write(&split_path, split).map_err(|e| os_failure(&e, &split_path))?;
            for source in py_sources.iter_mut() {
                if *source == vm {
                    *source = split_path.clone();
                }
            }
        }
        // embed_util.c's gc_collect is the real collection; the
        // runtime's deferring one stands in its place.
        let embed_util = embed_dir.join("port").join("embed_util.c");
        py_private_flags.insert(embed_util, vec![wasm_eh::GC_COLLECT_RENAME.to_owned()]);
        // mpy/eh FIRST: its setjmp.h must shadow wasi-libc's for every
        // MicroPython translation unit. Debug builds put mpy/debug/ ahead
        // of that, so ITS mpconfigport.h (settrace on) shadows the
        // production one for every translation unit - it must match the
        // debug embed tree's generated qstr tables.
        py_includes = vec![
            mpy_dir.join("eh"),
            mpy_dir.clone(),
            embed_dir.clone(),
            embed_dir.join("port"),
        ];
        py_cflags = vec!["-DWASMPLC_HAS_PY".into()];
        py_cflags.extend(exceptions.cflags());
        py_cflags.push(format!("-DWASMPLC_PY_STACK_LIMIT={}", wasm_eh::EH_PY_STACK_LIMIT));
        if py_debug {
            // The debugger stops by replay (mpy/eh/wasm_eh_setjmp.c).
            py_cflags.push("-DWASMPLC_DBG_REPLAY=1".into());
        }
        if py_debug {
            py_includes.insert(0, mpy_dir.join("debug"));
            py_cflags.push("-DWASMPLC_PY_DEBUG=1".into());
            if st_debug {
                // Both stop: the glue's hook uses the bridge's
                // control block, and the resume is the glue's.
                py_cflags.push("-DWASMPLC_ST_DEBUG=1".into());
            }
        }
        // The VM - every source but the bridge - is the same for every
        // program: compiled once and kept, like the freestanding libm
        // (compile_wasm's reusable_sources), so a build compiles the
        // bridge alone. A reusable source sees only its own flags, so
        // each gets the VM's directories as its own, in the same order;
        // never gen_dir, which is the program's.
        let vm_includes: Vec<String> = py_includes
            .iter()
            .chain(std::iter::once(&toolchain_dir()))
            .flat_map(|d| ["-I".to_owned(), path_text(d)])
            .collect();
        py_reusable = py_sources[1..].to_vec();
        for source in &py_reusable {
            py_private_flags
                .entry(source.clone())
                .or_default()
                .extend(vm_includes.iter().cloned());
        }
    }

    let mut plain_wasm = gen_dir.join("out.wasm");
    // A module with Python tasks links wasi-libc, which has the math
    // and the formatting the glue would otherwise bring - so it takes
    // none of the compiler's own: MicroPython keeps the libc it was
    // built and measured against.
    let freestanding: Vec<PathBuf> = if py_task_list.is_empty() {
        compiled.freestanding_sources.clone()
    } else {
        Vec::new()
    };
    let mut private_flags = compiled.private_flags.clone();
    if py_task_list.is_empty() {
        private_flags.extend(compiled.freestanding_flags.clone());
    }
    private_flags.extend(py_private_flags);
    let mut all_sources = compiled.sources.clone();
    all_sources.extend(py_sources);
    all_sources.extend(freestanding.iter().cloned());
    let mut include_dirs = py_includes;
    include_dirs.push(gen_dir.clone());
    include_dirs.push(toolchain_dir());
    compile_wasm(
        &all_sources,
        &include_dirs,
        &plain_wasm,
        &CompileOptions {
            system_include_dirs: compiled.system_include_dirs.clone(),
            wasi: !py_task_list.is_empty(),
            extra_cflags: py_cflags,
            private_flags,
            keep_names: st_debug,
            reusable_sources: freestanding.into_iter().chain(py_reusable).collect(),
            wasi_stack: Some(wasm_eh::EH_WASM_STACK),
            stack: Some(compiler.stack_bytes()),
        },
    )?;
    if !py_task_list.is_empty() {
        let optimized = gen_dir.join("out.opt.wasm");
        wasm_eh_pass(&plain_wasm, &optimized, hot_funcs::PY_HOT_FUNCTIONS, exceptions)?;
        plain_wasm = optimized;
        tasks.extend(py_meta.iter().cloned());
    } else if st_debug {
        // The debugger stops by a longjmp, which is a wasm exception
        // (mpy/eh/wasm_eh_setjmp.c), with or without a Python VM in the
        // module.
        let optimized = gen_dir.join("out.opt.wasm");
        wasm_eh_pass(&plain_wasm, &optimized, &[], exceptions)?;
        plain_wasm = optimized;
    }

    // The Python-only idle's one variable must not surface as a symbol
    // (no watch row, no aux exposure - the idle does not exist as far
    // as any user-facing surface is concerned).
    let idle_marker = format!(".{PY_IDLE_INSTANCE}.");
    let aux_symbols: Vec<Object> = compiled
        .aux_symbols
        .iter()
        .filter(|s| !python_str(s.get("path").unwrap_or(&Value::Null)).contains(&idle_marker))
        .cloned()
        .collect();
    // As IEC writes a path, from the resource on (wasmplc-core/spec/abi.md §4):
    // here the symbols leave the toolchain, and a compiler that
    // writes its paths otherwise says so.
    let mut all_symbols = pi_symbols.clone();
    all_symbols.extend(retain_symbols.iter().cloned());
    all_symbols.extend(aux_symbols);
    let symbols = compiler.leaving(&all_symbols);

    // I/O device manifest (wasmplc-core/spec/abi.md §5b): metadata-only, no C bridge
    // (the spliced VAR_GLOBAL AT declarations are ordinary located
    // variables already covered by pi_symbols above) -- [] for the
    // common case of a project with no io_map.json, which write_output
    // below still distinguishes from "has one, empty" via None/[] the
    // same way tasks already does.
    let io: Vec<Value> = match &io_map {
        Some(map) => generate_io_manifest(map, pi_symbols).map_err(spec_failure)?,
        None => Vec::new(),
    };

    let name = args
        .name
        .clone()
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| stem(&source));
    let version = if args.version != DEFAULT_VERSION {
        args.version.clone()
    } else {
        project_version
    };
    let mut compiler_identity = Map::new();
    compiler_identity.insert("name".into(), Value::from(compiler.name()));
    compiler_identity.insert("version".into(), Value::from(compiler.version()));
    let mut toolchain = Map::new();
    toolchain.insert("compiler".into(), Value::Object(compiler_identity));
    toolchain.insert("cc".into(), wasm_cc::identity());
    let mut identity = Map::new();
    // wasmplc-2: the bit-packed, address-derived process image of
    // wasmplc-1 (wasmplc-core/spec/abi.md §2a), with the values as IEC has them
    // (§6: a time as 64-bit nanoseconds, a STRING zero-ended) and
    // the paths as IEC writes them (§4). The `spec` path stays
    // wasmplc-0 -- a runtime accepts each, a module describing its own
    // layout.
    identity.insert("abi".into(), Value::from("wasmplc-2"));
    identity.insert("name".into(), Value::from(name.clone()));
    // The version is the USER's (wasmplc.json, Project settings) -
    // nothing here invents or bumps one. `--version` overrides it
    // for a build driven straight from the command line.
    identity.insert("version".into(), Value::from(version.clone()));
    identity.insert("git".into(), Value::Null);
    // Two builds of one version are told apart by WHEN, which is the
    // cheap half of provenance (wasmplc-core/spec/abi.md: identity carries
    // `built`: ISO8601). It is also the one thing two builds of one source
    // differ in, so SOURCE_DATE_EPOCH gives it (`built_at`).
    let epoch = std::env::var("SOURCE_DATE_EPOCH").ok();
    identity.insert("built".into(), Value::from(built_at(epoch.as_deref())?));
    // What built it, for a person: no runtime and no decoder reads
    // this to decide anything (wasmplc-core/spec/abi.md §4).
    identity.insert("toolchain".into(), Value::Object(toolchain));
    // The debugger's file indices, in the order py_bridge.c builds its
    // own table: tasks, then libraries (spec/libraries.md D4).
    // A glue that stops too has its files after them (iecf_glue.c,
    // DBG_FILE_BASE).
    let py_debug_files: Vec<String> = if py_debug {
        py_task_list
            .iter()
            .map(|t| file_name(&t.file))
            .chain(py_libs.iter().map(|f| file_name(f)))
            .collect()
    } else {
        Vec::new()
    };
    let st_debug_files: Vec<String> = if st_debug {
        compiled.st_debug_files.clone()
    } else {
        Vec::new()
    };
    let debug_files: Option<Vec<String>> = if py_debug || st_debug {
        Some(
            py_debug_files
                .iter()
                .chain(st_debug_files.iter())
                .cloned()
                .collect(),
        )
    } else {
        None
    };
    if let Some(files) = &debug_files {
        if files.len() > 16 {
            return Err(Exit::message(format!(
                "wasmplc-build: a debug build names 16 files and this project has \
                 {} a breakpoint can be in ({} Python, {} ST) - a runtime's breakpoint file table is that long",
                files.len(),
                py_debug_files.len(),
                st_debug_files.len()
            )));
        }
    }
    let debug_kind = if !py_debug_files.is_empty() && !st_debug_files.is_empty() {
        "st-py-debug"
    } else if py_debug {
        "py-debug"
    } else {
        "st-debug"
    };
    let io_value = Value::Array(io.clone());
    // Only a module that raises wasm exceptions has a form to require.
    let requires = if !py_task_list.is_empty() || st_debug {
        exceptions.requires()
    } else {
        None
    };
    write_output(
        &plain_wasm,
        &Value::Object(identity),
        &objects_value(&symbols),
        &out,
        Sections {
            requires: requires.as_ref(),
            tasks: Some(&objects_value(&tasks)),
            io: if io.is_empty() { None } else { Some(&io_value) },
            debug_files: debug_files.as_deref(),
            debug_kind,
        },
    )?;
    drop(tmp);

    print(&format!(
        "wrote {} ({} bytes) - pi_size={} retain_size={} aux_size={} symbols={} tasks={}{}{} io_devices={} \
         identity={name} {version} (compiled by {})",
        path_text(&out),
        file_size(&out)?,
        compiled.pi_size,
        compiled.retain_size,
        compiled.aux_size,
        symbols.len(),
        tasks.len(),
        if py_meta.is_empty() {
            String::new()
        } else {
            format!(" (python: {})", py_meta.len())
        },
        if py_debug || st_debug {
            " DEBUG (simulator-only, wasmplc.debug)"
        } else {
            ""
        },
        io.len(),
        compiler.name()
    ));
    // NO RETAIN WARNING ANY MORE (removed 2026-10-23, as its own comment
    // said to "once every runtime persists"): an ESP32 controller keeps
    // retained values in flash and a Linux controller in a file on the
    // medium it is configured for, each up to its save period behind
    // (spec/retain.md). What a given device can lose is the device's to
    // say - `retain` in its /info - not the build's to guess.
    // What these outputs do if the controller stops existing - a question
    // the scan watchdog turned from an edge case into a routine one, and
    // one this build can answer from io_map alone. Advisory by design:
    // plenty of devices genuinely do not care, and refusing them would be
    // wrong. The point is that nobody should have to already know to ask.
    if let Some(map) = &io_map {
        for line in output_safe_state_warnings(map) {
            eprint(&format!("wasmplc-build: warning: {line}."));
            eprint("  See DEPLOYMENT.md \"Outputs when the controller dies\".");
        }
    }
    controller_check(
        args.config.as_deref(),
        io_map.as_ref(),
        args.controllers_dir.as_deref(),
    );
    maybe_aot(args.aot, Some(&args.aot_target), &out)
}

/// The last second of the year 9999: `built` is written with four digits
/// of year.
const LAST_SECOND: i64 = 253_402_300_799;

/// When the module was built, as `wasmplc.identity` says it: now, or the
/// time in `source_date_epoch` - SOURCE_DATE_EPOCH, seconds since 1970, the
/// convention of reproducible builds
/// (<https://reproducible-builds.org/specs/source-date-epoch/>). With it
/// set, the same source and the same tools give the same bytes, so a module
/// can be checked by building it again with the time it carries. One that is
/// not a time is refused: a build that went on with the clock's would say
/// it is reproducible and not be.
fn built_at(source_date_epoch: Option<&str>) -> Result<String, Exit> {
    let Some(said) = source_date_epoch.filter(|s| !s.is_empty()) else {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        return Ok(iso_utc(now));
    };
    match said.parse::<i64>() {
        Ok(seconds) if (0..=LAST_SECOND).contains(&seconds) => Ok(iso_utc(seconds)),
        _ => Err(Exit::message(format!(
            "wasmplc-build: SOURCE_DATE_EPOCH is {said:?}, not a number of seconds since 1970"
        ))),
    }
}

/// `datetime.fromtimestamp(seconds, timezone.utc).isoformat(timespec="seconds")`.
fn iso_utc(seconds: i64) -> String {
    let days = seconds.div_euclid(86_400);
    let in_day = seconds.rem_euclid(86_400);
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}+00:00",
        in_day / 3600,
        in_day % 3600 / 60,
        in_day % 60
    )
}

// ---- the controller check --------------------------------------------------

/// A controller `based_on` another, whole: the base's every key, with
/// what `doc` states winning - `[identity]` key by key, never the base's
/// name. The server's server/src/descriptors.rs `on_its_base`, the same
/// rule: this tool does not import the server.
fn merge_controller(doc: &Map<String, Value>, base: &Map<String, Value>) -> Map<String, Value> {
    let mut out: Map<String, Value> = base
        .iter()
        .filter(|(k, _)| k.as_str() != "based_on")
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    for (k, v) in doc {
        if k != "identity" {
            out.insert(k.clone(), v.clone());
        }
    }
    let mut identity: Map<String, Value> = Map::new();
    if let Some(Value::Object(base_identity)) = base.get("identity") {
        for (k, v) in base_identity {
            if !matches!(k.as_str(), "manufacturer" | "id" | "label") {
                identity.insert(k.clone(), v.clone());
            }
        }
    }
    if let Some(Value::Object(own)) = doc.get("identity") {
        for (k, v) in own {
            identity.insert(k.clone(), v.clone());
        }
    }
    out.insert("identity".into(), Value::Object(identity));
    out
}

/// A YAML value as the JSON value Python's dict would be: a mapping's
/// keys as text (an integer key as its digits), YAML 1.2's core types.
fn yaml_to_json(yaml: &yaml_rust2::Yaml) -> Option<Value> {
    use yaml_rust2::Yaml;
    Some(match yaml {
        Yaml::Real(text) => {
            let number: f64 = text
                .parse()
                .ok()
                .or_else(|| match text.to_lowercase().as_str() {
                    ".inf" | "+.inf" => Some(f64::INFINITY),
                    "-.inf" => Some(f64::NEG_INFINITY),
                    ".nan" => Some(f64::NAN),
                    _ => None,
                })?;
            serde_json::Number::from_f64(number).map_or(Value::Null, Value::Number)
        }
        Yaml::Integer(n) => Value::from(*n),
        Yaml::String(s) => Value::from(s.clone()),
        Yaml::Boolean(b) => Value::from(*b),
        Yaml::Array(items) => Value::Array(items.iter().map(yaml_to_json).collect::<Option<_>>()?),
        Yaml::Hash(members) => {
            let mut m = Map::new();
            for (k, v) in members {
                let key = match k {
                    Yaml::String(s) => s.clone(),
                    Yaml::Integer(n) => n.to_string(),
                    Yaml::Boolean(b) => if *b { "True" } else { "False" }.to_owned(),
                    Yaml::Real(r) => r.clone(),
                    Yaml::Null => "None".to_owned(),
                    _ => return None,
                };
                m.insert(key, yaml_to_json(v)?);
            }
            Value::Object(m)
        }
        Yaml::Null => Value::Null,
        Yaml::Alias(_) | Yaml::BadValue => return None,
    })
}

/// A descriptor, read as the server reads it: safe YAML 1.2, a mapping
/// at the top. Any failure is one answer: no descriptor.
fn load_descriptor(path: &Path) -> Option<Map<String, Value>> {
    let bytes = std::fs::read(path).ok()?;
    let text = String::from_utf8(bytes).ok()?;
    let docs = yaml_rust2::YamlLoader::load_from_str(&text).ok()?;
    // ruamel's load() takes one document: a second is its ComposerError.
    if docs.len() > 1 {
        return None;
    }
    match docs.first().and_then(yaml_to_json) {
        Some(Value::Object(m)) => Some(m),
        _ => None,
    }
}

/// Is this project consistent with the controller type it says it targets?
///
/// The half of the capability comparison that needs NO DEVICE
/// (wasmplc_capabilities): a project driving i2c whose declared
/// controller has no i2c bus is wrong the moment it is built, and the
/// descriptor on disk is enough to say so. Waiting for a deploy to find
/// it means finding it in front of a cabinet.
///
/// What this deliberately does NOT check is what only a device can
/// answer - the WAMR generation, the AOT format, and the bus set of the
/// FLASHED image, which differs from the board's (wasmplc-runtime-zephyr/spec/zephyr-controller.md §8.1).
/// Those belong to staging, against the device's own report.
///
/// Advisory, not fatal, and the reason is that a descriptor is a
/// statement about a board while the firmware is a statement about one
/// image of it. A build that refused here would be refusing on the
/// weaker of the two sources - and a project targeting a board whose
/// firmware was extended is a legitimate thing to have.
///
/// The descriptors are YAML (spec/file-formats.md §3), read with
/// yaml-rust2: maintained (the serde_yaml crate is not), YAML 1.2's core
/// schema as ruamel's safe loader reads it, and already what this
/// crate's tests read the catalog with. ruamel was an optional import in
/// the Python, with a note when it was missing; the reader is always
/// here, so that note is gone.
fn controller_check(
    config_path: Option<&Path>,
    io_map: Option<&Value>,
    controllers_dir: Option<&Path>,
) {
    let Some(config_path) = config_path else {
        return;
    };
    // a malformed wasmplc.json is already the caller's error
    let Ok(doc) = load_json_file(config_path) else {
        return;
    };
    let controller = match &doc {
        Value::Object(m) => m.get("controller").cloned().unwrap_or(Value::Null),
        _ => Value::Null,
    };
    if !counts_as_true(&controller) {
        return; // most projects name no controller; that is not a finding
    }
    let controller_repr = python_repr(&controller);
    let controller_text = python_str(&controller);

    let Some(controllers_dir) = controllers_dir else {
        // There is no default any more, and the reason is spec/catalog-
        // editing.md §8.2: while one existed, a CLI build checked against
        // the repository's files while a server-driven build checked a
        // database row - the same concept in two locations, free to
        // disagree at runtime. A person aiming this tool at source is not
        // the same thing as a default that quietly makes source
        // authoritative, so say what was skipped and how to ask for it.
        eprint(&format!(
            "wasmplc-build: note: the project targets controller {controller_repr}; pass \
             --controllers-dir to check its I/O against a descriptor (the \
             engineering server passes the one from its catalog; in a checkout \
             it is catalog/controllers)."
        ));
        return;
    };

    let descriptor_path = controllers_dir.join(format!("{controller_text}.yaml"));
    let descriptor = (|| {
        let mut descriptor = load_descriptor(&descriptor_path)?;
        // A controller based on another (spec/hardware-pictures.md §5a) has
        // its base's buses: the base is read from beside it, and merged.
        if let Some(Value::String(base_id)) = descriptor.get("based_on").cloned() {
            let base = load_descriptor(&controllers_dir.join(format!("{base_id}.yaml")))?;
            descriptor = merge_controller(&descriptor, &base);
        }
        // A board on a module (an ESP32-S3 N8) states no buses: they are
        // its platform's, read from the `platforms` directory beside this
        // one - catalog/platforms in a checkout, and where the server
        // writes it for a build (server/src/descriptors.rs `on_its_platform`,
        // the same rule).
        if !descriptor.contains_key("buses") {
            if let Some(Value::String(platform_id)) = descriptor.get("platform").cloned() {
                let platform_path = controllers_dir
                    .parent()
                    .unwrap_or(Path::new(""))
                    .join("platforms")
                    .join(format!("{platform_id}.yaml"));
                if platform_path.is_file() {
                    let platform = load_descriptor(&platform_path)?;
                    if let Some(buses @ Value::Array(_)) = platform.get("buses") {
                        descriptor.insert("buses".into(), buses.clone());
                    }
                }
            }
        }
        Some(descriptor)
    })();
    let Some(descriptor) = descriptor else {
        // A project can name a controller this device has no descriptor
        // for - a catalog that travelled without one, or a newer id. Say
        // so rather than checking nothing silently.
        eprint(&format!(
            "wasmplc-build: warning: the project targets controller {controller_repr}, \
             which this toolchain has no descriptor for ({}) - \
             its I/O could not be checked.",
            path_text(&descriptor_path)
        ));
        return;
    };

    let capabilities = wasmplc_capabilities::controller_capabilities(&descriptor);
    let needs = wasmplc_capabilities::project_needs(io_map);
    let findings = wasmplc_capabilities::check(&capabilities, None, Some(&needs));
    for f in &findings {
        eprint(&format!(
            "wasmplc-build: warning: controller {controller_text}: {}.",
            f.message
        ));
    }
    if !findings.is_empty() {
        eprint(
            "  The device is asked the same question again at deploy, where \
             the FIRMWARE answers rather than the board (spec/API.md §2).",
        );
    }
}

// ---- loops -----------------------------------------------------------------

/// `"strict_loops": false` in wasmplc.json opts a project out of the
/// refusal (the warnings still print). Default on: a device builder gets
/// the guarantee without asking, and turning it off is a decision someone
/// made and can be found in the project file - not a flag nobody sees.
/// THE FORM OF WASM EXCEPTIONS a build emits (wasm_eh.rs): `--exceptions`,
/// else wasmplc.json's `"exceptions"`, else [`wasm_eh::ExceptionForm::DEFAULT`].
/// A project says `"legacy"` to run on a controller whose firmware predates
/// WAMR-2.4.6-wasmplc.7 - a decision somebody made, findable later, as
/// `strict_loops` is. A value that is neither form is refused.
fn exception_form(args: &Args) -> Result<wasm_eh::ExceptionForm, Exit> {
    if let Some(name) = args.exceptions.as_deref() {
        // the parser allowed only the two names
        return Ok(wasm_eh::ExceptionForm::named(name).unwrap_or(wasm_eh::ExceptionForm::DEFAULT));
    }
    let said = args
        .config
        .as_deref()
        .and_then(|path| load_json_file(path).ok())
        .and_then(|doc| doc.as_object().and_then(|m| m.get("exceptions")).cloned());
    match said {
        None | Some(Value::Null) => Ok(wasm_eh::ExceptionForm::DEFAULT),
        Some(Value::String(name)) => wasm_eh::ExceptionForm::named(&name).ok_or_else(|| {
            Exit::message(format!(
                "wasmplc-build: wasmplc.json: \"exceptions\" is \"legacy\" or \"exnref\", not {name:?}"
            ))
        }),
        Some(other) => Err(Exit::message(format!(
            "wasmplc-build: wasmplc.json: \"exceptions\" is \"legacy\" or \"exnref\", not {other}"
        ))),
    }
}

fn project_strict_loops(config_path: Option<&Path>) -> Result<bool, Exit> {
    let Some(path) = config_path else {
        return Ok(true);
    };
    let doc = match load_json_file(path) {
        Ok(doc) => doc,
        // OSError and JSONDecodeError were caught; a UnicodeDecodeError was
        // not (load_config_model, before this, has refused it already).
        Err(JsonFileError::Os(_)) => return Ok(true),
        Err(JsonFileError::Value(text)) if text.starts_with("'utf-8' codec") => {
            return Err(Exit::uncaught("UnicodeDecodeError", text))
        }
        Err(JsonFileError::Value(_)) => return Ok(true),
    };
    let value = match &doc {
        Value::Object(m) => m.get("strict_loops").cloned().unwrap_or(Value::Bool(true)),
        _ => Value::Bool(true),
    };
    Ok(value != Value::Bool(false))
}

fn check_loops(args: &Args, strict: bool) -> Result<(), Exit> {
    let mut sources: BTreeMap<String, String> = BTreeMap::new();
    for path in args.source.iter().chain(args.py.iter()) {
        // a missing file is the compiler's complaint, not this one's
        if let Ok(text) = read_text_lossy(path) {
            sources.insert(file_name(path), text);
        }
    }
    let (refused, warned) = check_files(&sources);

    for f in &warned {
        eprint(&format!("wasmplc-build: warning: {}", f.message()));
    }
    if refused.is_empty() {
        return Ok(());
    }
    let report = format_report(&refused, true);
    if !strict {
        // Opted out in wasmplc.json: still say it, because "we decided to
        // allow this" and "nobody noticed" must not look the same.
        eprint(&format!(
            "wasmplc-build: warning: strict_loops is off -\n{report}"
        ));
        return Ok(());
    }
    Err(Exit::message(format!(
        "wasmplc-build: {report}\n  (a project may opt out with \"strict_loops\": false in wasmplc.json)"
    )))
}

// ---- AOT -------------------------------------------------------------------

/// `--aot`: the module just written, compiled for `aot_target` beside
/// it (the Python's `_maybe_aot(args)`).
pub fn maybe_aot(aot: bool, aot_target: Option<&str>, out: &Path) -> Result<(), Exit> {
    if !aot {
        return Ok(());
    }
    let target = aot_target.filter(|t| !t.is_empty()).unwrap_or("host");
    let mut wasm_path = out.to_path_buf();
    let aot_path = with_suffix(out, ".aot");
    if suffix(&wasm_path) == ".aot" {
        // `-o x.aot --aot`: the .aot is what was asked for, so the portable
        // module just written there moves to its .wasm sibling - where
        // `-o x.wasm --aot` would have put it - and is compiled from there.
        wasm_path = with_suffix(out, ".wasm");
        std::fs::rename(out, &wasm_path).map_err(|e| os_failure(&e, out))?;
        print(&format!(
            "moved the module to {}, for {}",
            path_text(&wasm_path),
            path_text(&aot_path)
        ));
    }
    if aot_compile(&wasm_path, &aot_path, target, false, None)? {
        print(&format!("wrote {} (AOT via wamrc)", path_text(&aot_path)));
    } else {
        eprint(
            "wasmplc-build: --aot requested but no wamrc found - set WASMPLC_WAMRC_BIN \
             or put it on PATH (an external, like matiec); skipped",
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A module as the linker leaves it: the two heap bounds exported,
    /// with or without a memory.grow; written by wasm-opt from text.
    fn heap_bounds_module(dir: &Path, grows: bool) -> PathBuf {
        let wat = dir.join(if grows { "grows.wat" } else { "fixed.wat" });
        let wasm = wat.with_extension("wasm");
        let body = if grows {
            "(drop (memory.grow (i32.const 1)))"
        } else {
            "(nop)"
        };
        std::fs::write(
            &wat,
            format!(
                "(module (memory 2)\n\
                 (global (mut i32) (i32.const 32768)) (export \"__stack_pointer\" (global 0))\n\
                 (global i32 (i32.const 40000)) (export \"__data_end\" (global 1))\n\
                 (global i32 (i32.const 40016)) (export \"__heap_base\" (global 2))\n\
                 (func (export \"scan\") {body}))"
            ),
        )
        .unwrap();
        let wasm_opt = find_wasm_opt().expect("wasm-opt, as the build needs it");
        let status = std::process::Command::new(&wasm_opt)
            .arg(&wat)
            .arg("-o")
            .arg(&wasm)
            .status()
            .unwrap();
        assert!(status.success());
        wasm
    }

    fn exports_heap_bounds(wasm_opt: &str, module: &Path) -> (bool, bool) {
        let text = std::process::Command::new(wasm_opt)
            .arg(module)
            .args(["-S", "-o", "-"])
            .output()
            .unwrap()
            .stdout;
        let text = String::from_utf8_lossy(&text);
        (
            text.contains("(export \"__heap_base\""),
            text.contains("(export \"__data_end\""),
        )
    }

    #[test]
    fn heap_bounds_stay_where_nothing_grows_the_memory() {
        let dir = tempfile::tempdir().unwrap();
        let module = heap_bounds_module(dir.path(), false);
        let wasm_opt = find_wasm_opt().unwrap();
        heap_bounds_for(&wasm_opt, &module, wasm_eh::ExceptionForm::DEFAULT).unwrap();
        assert_eq!(exports_heap_bounds(&wasm_opt, &module), (true, true));
    }

    #[test]
    fn heap_bounds_go_where_something_grows_the_memory() {
        let dir = tempfile::tempdir().unwrap();
        let module = heap_bounds_module(dir.path(), true);
        let wasm_opt = find_wasm_opt().unwrap();
        heap_bounds_for(&wasm_opt, &module, wasm_eh::ExceptionForm::DEFAULT).unwrap();
        assert_eq!(exports_heap_bounds(&wasm_opt, &module), (false, false));
        // and the rest stays
        let text = std::process::Command::new(&wasm_opt)
            .arg(&module)
            .args(["-S", "-o", "-"])
            .output()
            .unwrap()
            .stdout;
        let text = String::from_utf8_lossy(&text);
        assert!(text.contains("(export \"scan\"") && text.contains("(export \"__stack_pointer\""));
    }

    #[test]
    fn built_is_an_iso_utc_time_to_the_second() {
        for unset in [None, Some("")] {
            let built = built_at(unset).unwrap();
            assert_eq!(built.len(), "2026-12-17T10:00:00+00:00".len());
            assert!(built.ends_with("+00:00"));
        }
    }

    #[test]
    fn source_date_epoch_gives_the_time_built() {
        assert_eq!(built_at(Some("0")).unwrap(), "1970-01-01T00:00:00+00:00");
        assert_eq!(
            built_at(Some("1767225599")).unwrap(),
            "2025-12-31T23:59:59+00:00"
        );
        for wrong in ["yesterday", "-1", "1.5", "2026-01-01", "253402300800"] {
            let refused = built_at(Some(wrong)).unwrap_err().message.unwrap();
            assert!(
                refused.contains("SOURCE_DATE_EPOCH") && refused.contains(wrong),
                "{refused}"
            );
        }
    }

    #[test]
    fn a_based_on_controller_keeps_its_own_identity() {
        let base: Map<String, Value> =
            serde_json::from_str(r#"{"identity": {"id": "b", "label": "B", "family": "f"}, "buses": [1], "based_on": "x"}"#)
                .unwrap();
        let doc: Map<String, Value> =
            serde_json::from_str(r#"{"identity": {"id": "d"}, "based_on": "b"}"#).unwrap();
        let merged = merge_controller(&doc, &base);
        assert_eq!(
            Value::Object(merged),
            serde_json::json!({"identity": {"family": "f", "id": "d"}, "buses": [1], "based_on": "b"})
        );
    }

    #[test]
    fn pou_references_are_case_folded() {
        let model = serde_json::json!({"instances": [{"name": "i", "pou": "main"}]});
        assert!(validate_pou_refs("program MAIN\nEND_PROGRAM", &model).is_ok());
        let missing = validate_pou_refs("PROGRAM other\nEND_PROGRAM", &model).unwrap_err();
        assert_eq!(
            missing.message.unwrap(),
            "wasmplc-build: task instance 'i' references PROGRAM 'main', which no source file declares"
        );
    }
}
