//! The two IEC compilers' middles (build.py's `Front`, `Compiled`,
//! `Matiec` and `Iecf`): the project as one IEC text in, C and what the
//! module's sections say about it out.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
#[cfg(not(target_os = "wasi"))]
use std::process::{Command, Stdio};
use std::time::Duration;
#[cfg(not(target_os = "wasi"))]
use std::time::Instant;

use regex::Regex;
use serde_json::{Map, Value};
use wasmplc_modkit::gen_layout::GenerateError as LayoutError;
use wasmplc_modkit::python_text::str_repr;

use super::python_behaviour::{
    eprint, file_name, os_error_class, os_error_text, path_text, print_flush,
    read_text_or_traceback, run_captured, universal_newlines, Exit,
};
use super::{glob_suffix, modkit_dir, toolchain_dir, Args};
use crate::iecf_module::{self, DebugFile};
use crate::matiec_aux::{generate_aux_bridge, generate_sfc_bridge};
use crate::matiec_hints::hints as matiec_hints;
use crate::matiec_retain::{generate_retain_bridge, retained_aggregate_fields};
use crate::matiec_symbols::{check_unique_locations, extract_symbols, iec_paths};
use crate::matiec_tasks::{
    common_ticktime_us, gate_divisors, generate_task_bridge, instrument_task_dispatch, parse_tasks,
};
use crate::project_globals::remap_diagnostics;
use crate::py_tasks::RetainField;

/// A JSON object: a symbol, a task, as the sections write them.
pub type Object = Map<String, Value>;

/// The IEC compilers, by `--compiler` / `WASMPLC_COMPILER`.
pub const COMPILERS: [&str; 2] = ["matiec", "iecf"];

/// What the shared front of `cmd_st` hands a compiler's middle: the
/// project as one IEC text - the POUs, the CONFIGURATION generated from
/// the task model, the globals and the I/O channels spliced in - and
/// where its lines came from.
pub struct Front {
    /// The file the user named; diagnostics are said against it.
    pub source: PathBuf,
    /// The text the compiler reads: `source` itself, or the assembled
    /// copy in `gen_dir`.
    pub source_path: PathBuf,
    /// A directory of this build's own, for whatever the compiler writes.
    pub gen_dir: PathBuf,
    /// globals.gvl, or None; and where its lines landed in `source_path`
    /// (first line, line count) - (0, 0) when it was not spliced.
    pub globals_file: Option<PathBuf>,
    pub globals_lines: (usize, usize),
    /// The structured task model (spec/task-config.md), or None: the
    /// source carries its own CONFIGURATION.
    pub config_model: Option<Value>,
    /// The Python tasks' RETAIN keys, as retain-region fields.
    pub py_retain_fields: Vec<RetainField>,
    /// The TASKs Python runs: declared in the CONFIGURATION, no program.
    pub py_task_names: Vec<String>,
    /// A debug build whose ST statements stop (spec/debugging.md §2c):
    /// asked for, no Python task in the project, and a compiler that can.
    pub st_debug: bool,
    /// The form of wasm exceptions the module is built in (wasm_eh.rs).
    pub exceptions: super::wasm_eh::ExceptionForm,
    /// Which lines of `source` are which of the user's files:
    /// (name, first line, line count). The build service joins a
    /// project's files into one; a breakpoint is said in the user's.
    pub source_map: Vec<DebugFile>,
}

/// What a compiler's middle hands the shared back: C to compile, and
/// what the module's sections say about it. The back knows no compiler -
/// it compiles these to wasm32, and writes the identity, the symbols, the
/// tasks and the I/O manifest (wasmplc-core/spec/abi.md §4).
pub struct Compiled {
    /// The program's C and the compiler's glue, in link order.
    pub sources: Vec<PathBuf>,
    pub system_include_dirs: Vec<PathBuf>,
    /// Flags for single files of `sources`.
    pub private_flags: BTreeMap<PathBuf, Vec<String>>,
    /// What the glue needs when the module links no C library (the math
    /// and the formatting under the standard functions), and its flags. A
    /// module with Python tasks links wasi-libc and takes none of it.
    pub freestanding_sources: Vec<PathBuf>,
    pub freestanding_flags: BTreeMap<PathBuf, Vec<String>>,
    /// The symbols, by region (wasmplc-core/spec/abi.md §2a, §5, §5a), and each
    /// region's size in bytes.
    pub pi_symbols: Vec<Object>,
    pub pi_size: i64,
    pub retain_symbols: Vec<Object>,
    pub retain_size: i64,
    pub aux_symbols: Vec<Object>,
    pub aux_size: i64,
    /// `wasmplc.tasks`, in dispatch order (wasmplc-core/spec/abi.md §3).
    pub tasks: Vec<Object>,
    /// A debug build of ST: the files a breakpoint can be in, by the
    /// index the module knows them by. Empty otherwise.
    pub st_debug_files: Vec<String>,
}

/// A Python RETAIN key as the dict the Python passed the bridges:
/// `{path, c_name, type, key, default}`.
pub fn retain_field_object(field: &RetainField) -> Object {
    use crate::py_tasks::RetainDefault;
    let mut m = Map::new();
    m.insert("path".into(), Value::from(field.path.clone()));
    m.insert("c_name".into(), Value::from(field.c_name.clone()));
    m.insert("type".into(), Value::from(field.iec_type.clone()));
    m.insert("key".into(), Value::from(field.key.clone()));
    let default = match &field.default {
        RetainDefault::Bool(b) => Value::from(*b),
        RetainDefault::Int(n) => n
            .as_i64()
            .map(Value::from)
            .unwrap_or_else(|| serde_json::from_str(&n.to_string()).unwrap_or(Value::Null)),
        RetainDefault::Float(f) => Value::from(*f),
    };
    m.insert("default".into(), default);
    m
}

/// What a gen_layout-style error ends the build with: a SpecError is
/// `wasmplc-build: {exc}`, an OSError the traceback's last line.
pub fn layout_failure(error: LayoutError) -> Exit {
    match error {
        LayoutError::Spec(e) => Exit::message(format!("wasmplc-build: {e}")),
        LayoutError::Io(e) => Exit::uncaught(os_error_class(&e), e),
    }
}

/// Where the Python caught nothing around a call that can raise
/// SpecError: the traceback's last line.
fn layout_traceback(error: LayoutError) -> Exit {
    match error {
        LayoutError::Spec(e) => Exit::uncaught("gen_layout.SpecError", e),
        LayoutError::Io(e) => Exit::uncaught(os_error_class(&e), e),
    }
}

/// `subprocess.run(argv, capture_output=True, text=True,
/// errors="replace", timeout=...)`: None when it could not start or took
/// too long (the Python's OSError and TimeoutExpired, which `version()`
/// takes as "unknown").
#[cfg(not(target_os = "wasi"))]
pub(super) fn run_with_timeout(
    program: &str,
    args: &[&str],
    timeout: Duration,
) -> Option<(i32, String, String)> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::inherit())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if started.elapsed() < timeout => std::thread::sleep(Duration::from_millis(5)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let output = child.wait_with_output().ok()?;
    Some((
        super::python_behaviour::return_code(&output.status.into()),
        universal_newlines(String::from_utf8_lossy(&output.stdout).into_owned()),
        universal_newlines(String::from_utf8_lossy(&output.stderr).into_owned()),
    ))
}

/// WASI (the browser): the host runs it to its end, with no clock to stop
/// it by.
#[cfg(target_os = "wasi")]
pub(super) fn run_with_timeout(
    program: &str,
    args: &[&str],
    _timeout: Duration,
) -> Option<(i32, String, String)> {
    let output = wasmplc_modkit::process::Command::new(program)
        .args(args)
        .output()
        .ok()?;
    Some((
        super::python_behaviour::return_code(&output.status),
        universal_newlines(String::from_utf8_lossy(&output.stdout).into_owned()),
        universal_newlines(String::from_utf8_lossy(&output.stderr).into_owned()),
    ))
}

/// The matiec paths from the environment: `WASMPLC_MATIEC_DIR` is the
/// one-var form (the checkout root - `iec2c` sits at its top after
/// `make`, `lib/` beside it); the explicit `WASMPLC_MATIEC_BIN` /
/// `WASMPLC_MATIEC_LIB` pair still wins wherever it is set, for layouts
/// that differ. Shared by plctest and the test fixtures so every
/// entry point resolves identically.
pub fn matiec_env() -> (Option<String>, Option<String>) {
    let set = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
    let dir = set("WASMPLC_MATIEC_DIR");
    let bin = set("WASMPLC_MATIEC_BIN")
        .or_else(|| dir.as_ref().map(|d| path_text(&Path::new(d).join("iec2c"))));
    let lib = set("WASMPLC_MATIEC_LIB")
        .or_else(|| dir.as_ref().map(|d| path_text(&Path::new(d).join("lib"))));
    (bin, lib)
}

/// iecf's extensions a build switches on (iecf's docs/extensions.md):
/// `--iecf-extension`, each one a name or a pack (`codesys`), else
/// `WASMPLC_IECF_EXTENSIONS` (the server's `[toolchain] iecf_extensions`),
/// names apart by commas or spaces. None by default: a program is then
/// IEC 61131-3 as Ed.3 has it. matiec has none.
pub fn iecf_extensions(given: &[String]) -> Vec<String> {
    if !given.is_empty() {
        return given.to_vec();
    }
    let named = std::env::var("WASMPLC_IECF_EXTENSIONS")
        .unwrap_or_default()
        .replace(',', " ");
    crate::project_io::python_split(&named)
        .into_iter()
        .map(str::to_owned)
        .collect()
}

/// Which IEC compiler builds the program: `--compiler`, else
/// `WASMPLC_COMPILER` (the server's `[toolchain] compiler`), else iecf,
/// as the server. One global setting, to compare the two on the same
/// projects (wasmplc-core/spec/abi-revision.md §11).
pub fn compiler_name(given: Option<&str>) -> Result<String, Exit> {
    let from_env = std::env::var("WASMPLC_COMPILER").ok();
    let name = given
        .filter(|g| !g.is_empty())
        .map(str::to_owned)
        .or(from_env.filter(|e| !e.is_empty()))
        .unwrap_or_else(|| "iecf".to_owned());
    let name = crate::project_io::python_strip(&name).to_lowercase();
    if !COMPILERS.contains(&name.as_str()) {
        return Err(Exit::message(format!(
            "wasmplc-build: unknown compiler {} - --compiler / WASMPLC_COMPILER is one of {}",
            str_repr(&name),
            COMPILERS.join(", ")
        )));
    }
    Ok(name)
}

/// matiec's middle: `iec2c` turns the text into C, and the bridges of
/// matiec_*.rs make that C a module of the ABI (wasmplc-toolchain/wasmplc-build/MATIEC.md).
pub struct Matiec {
    pub bin: String,
    pub lib: String,
}

/// iecf's middle: `iecf build` turns the text into portable C around
/// one context and a symbol table of its own, and `iecf_glue.c` is the
/// platform that C asks for (wasmplc-toolchain/wasmplc-build/IECF.md).
pub struct Iecf {
    pub bin: String,
    pub extensions: Vec<String>,
    tick_us: i64,
    py_divisors: Vec<(String, i64)>,
    py_paths: Vec<String>,
}

/// The configured compiler.
pub enum Compiler {
    Matiec(Matiec),
    Iecf(Iecf),
}

impl Matiec {
    pub fn new(args: &Args) -> Result<Self, Exit> {
        let (env_bin, env_lib) = matiec_env();
        let bin = args
            .matiec_bin
            .clone()
            .filter(|b| !b.is_empty())
            .or(env_bin);
        let lib = args
            .matiec_lib
            .clone()
            .filter(|l| !l.is_empty())
            .or(env_lib);
        let Some(bin) = bin.filter(|b| Path::new(b).exists()) else {
            return Err(Exit::message(
                "wasmplc-build: matiec binary not found - pass --matiec-bin or set \
                 WASMPLC_MATIEC_DIR to your matiec checkout (see wasmplc-toolchain/wasmplc-build/README.md; \
                 matiec is an external dependency this repo doesn't vendor or bundle)",
            ));
        };
        let Some(lib) = lib.filter(|l| Path::new(l).is_dir()) else {
            return Err(Exit::message(
                "wasmplc-build: matiec's lib/ directory not found - pass --matiec-lib or \
                 set WASMPLC_MATIEC_DIR (its lib/ is used) / WASMPLC_MATIEC_LIB",
            ));
        };
        Ok(Matiec { bin, lib })
    }

    /// What `iec2c -v` says of itself - "0.1", and its changeset when
    /// the build recorded one. For a person (the identity's `toolchain`);
    /// nothing decides anything by it.
    pub fn version(&self) -> String {
        let Some((_, stdout, stderr)) =
            run_with_timeout(&self.bin, &["-v"], Duration::from_secs(10))
        else {
            return "unknown".into();
        };
        let text = format!("{stdout}{stderr}");
        let version = Regex::new(r"version\s+(\S+)").expect("a valid pattern");
        let changeset = Regex::new(r"changeset id:[ \t]*(\S+)").expect("a valid pattern");
        let Some(found) = version.captures(&text) else {
            return "unknown".into();
        };
        match changeset.captures(&text) {
            Some(c) => format!("{} ({})", &found[1], &c[1]),
            None => found[1].to_owned(),
        }
    }

    pub fn middle(&self, front: &Front) -> Result<Compiled, Exit> {
        let gen_dir = &front.gen_dir;
        let source_path = &front.source_path;
        let globals_lines = front.globals_lines;
        let source_text_of = |p: &Path| path_text(p);
        print_flush(&format!(
            "iec2c: compiling {} (matiec)",
            file_name(&front.source)
        ));
        // -r: Ed.3's references (REF_TO, REF(), ^, NULL), which matiec
        // leaves off unless asked - iecf has them, and a project must not
        // build with one compiler only for want of a flag (MATIEC.md §1).
        let result = run_captured(
            OsStr::new(&self.bin),
            &["-r", "-I", &self.lib, &path_text(source_path)],
            Some(gen_dir),
        )
        .map_err(|e| Exit::uncaught(os_error_class(&e), os_error_text(&e, Path::new(&self.bin))))?;
        let globals_name = front
            .globals_file
            .as_deref()
            .map(path_text)
            .unwrap_or_else(|| "None".into());
        if result.returncode != 0 {
            // matiec prints `<file>:<line>: error: …` against the file it was
            // handed - the spliced temp copy. Its line numbers already match
            // the user's source (the VAR_GLOBAL/VAR_EXTERNAL blocks are spliced
            // inline, adding no lines - project_io); rewrite the temp path
            // back to the user's filename so the whole `file:line:` reads right.
            let mut diag = format!("{}{}", result.stdout, result.stderr);
            // What matiec refuses without saying why, said - before the
            // path rewrite, against the text matiec actually read.
            let explained = matiec_hints(&diag, &read_text_or_traceback(source_path)?);
            if globals_lines.1 != 0 {
                // globals.gvl's own lines, said as its own (project_globals).
                diag = remap_diagnostics(
                    &diag,
                    &source_text_of(source_path),
                    globals_lines.0,
                    globals_lines.1,
                    &globals_name,
                );
            }
            diag = diag.replace(&path_text(source_path), &path_text(&front.source));
            if !explained.is_empty() {
                diag = format!(
                    "{}\n\n{}\n",
                    diag.trim_end_matches('\n'),
                    explained.join("\n")
                );
            }
            return Err(Exit::message(format!(
                "wasmplc-build: matiec failed to compile {}:\n{diag}",
                path_text(&front.source)
            )));
        }
        // On success iec2c lists the files it generated (and any warnings) -
        // forward that instead of swallowing it; warnings used to be visible
        // only when the compile *failed*.
        let iec2c_output = format!("{}{}", result.stdout, result.stderr);
        let iec2c_output = crate::project_io::python_strip(&iec2c_output);
        if !iec2c_output.is_empty() {
            print_flush(&iec2c_output.replace(&path_text(source_path), &path_text(&front.source)));
        }

        // POUS.c is deliberately excluded: matiec's own Config*.c/Res*.c
        // already `#include "POUS.c"` inline (that's why its functions are
        // `static` - to avoid duplicate symbols across those two
        // translation units), so compiling it again standalone here is
        // simply wrong, not just redundant - it lacks the header prologue
        // POUS.c assumes its includer already pulled in.
        let config_sources: Vec<PathBuf> = glob_suffix(gen_dir, ".c")
            .into_iter()
            .filter(|f| file_name(f) != "POUS.c")
            .collect();
        if config_sources.is_empty() {
            let hint = if front.config_model.is_some() {
                "the generated CONFIGURATION (from --config) is valid".to_owned()
            } else {
                format!("{} has a CONFIGURATION", path_text(&front.source))
            };
            return Err(Exit::message(format!(
                "wasmplc-build: matiec produced no .c files in {} - check {hint}",
                path_text(gen_dir)
            )));
        }

        // iec2c exits 0 on duplicate located addresses; catch them here
        // with a real message instead of letting the C stage die weirdly.
        check_unique_locations(gen_dir).map_err(layout_failure)?;

        // RETAIN ARRAYS AND STRUCTURES, KEPT ELEMENT BY ELEMENT
        // (matiec_retain::retained_aggregate_fields): matiec lists neither,
        // so the build reads them off the program text and expands them.
        // What cannot be kept - an enumeration inside, bounds that are not
        // numbers, too many values - is refused by name, every one at once,
        // at the line the user wrote it on.
        let (aggregate_fields, aggregate_errors) =
            retained_aggregate_fields(&read_text_or_traceback(source_path)?, gen_dir)
                .map_err(layout_traceback)?;
        if !aggregate_errors.is_empty() {
            let source_name = path_text(source_path);
            let mut diag = aggregate_errors
                .iter()
                .map(|(line, text)| format!("{source_name}:{line}: {text}"))
                .collect::<Vec<_>>()
                .join("\n");
            if globals_lines.1 != 0 {
                diag = remap_diagnostics(
                    &diag,
                    &source_name,
                    globals_lines.0,
                    globals_lines.1,
                    &globals_name,
                );
            }
            return Err(Exit::message(format!(
                "wasmplc-build: {}",
                diag.replace(&source_name, &path_text(&front.source))
            )));
        }

        let extra_fields: Vec<Object> = front
            .py_retain_fields
            .iter()
            .map(retain_field_object)
            .collect();
        let (retain_symbols, retain_size) =
            generate_retain_bridge(gen_dir, &extra_fields, &aggregate_fields)
                .map_err(layout_failure)?;

        // Per-task profiling bridge (wasmplc-core/spec/abi.md §3): adds a task_run export
        // scan_engine only calls during an opt-in `profile` command, never
        // during normal RUN. Same fatal-on-mismatch convention as the retain
        // bridge above -- matiec's RES0_run__ shape is stable and this
        // module's own tests pin it, so a mismatch here means something
        // about the CONFIGURATION this build doesn't support yet (multiple
        // RESOURCEs, non-INTERVAL tasks), worth failing loudly on rather
        // than silently shipping a module with no profiling support.
        let tasks = generate_task_bridge(gen_dir).map_err(layout_failure)?;
        // Lets the watchdog name the task that hung. 0 sites = not
        // instrumentable (two tasks, one POU body); the module is
        // still valid, its faults just name no task.
        let parsed = parse_tasks(gen_dir).map_err(layout_failure)?;
        instrument_task_dispatch(gen_dir, &parsed).map_err(layout_failure)?;

        // Non-located, non-retained variables (plain PROGRAM locals + FB
        // interface members, e.g. a TON timer's ET/Q) -- matiec_glue.c
        // unconditionally references aux_t/wasmplc_aux_backup_window regardless of
        // whether this project has any (an empty aux_t is a valid, if
        // trivial, 0-byte region), so this must succeed for every project,
        // same fatal-on-mismatch convention as the bridges above.
        let user_source = read_text_or_traceback(&front.source)?;
        let (aux_symbols, aux_size, unwatched) =
            generate_aux_bridge(gen_dir, &user_source, Path::new(&self.lib))
                .map_err(layout_failure)?;
        if !unwatched.is_empty() {
            // Said once, by name: otherwise the only sign is a variable
            // that never shows a live value.
            // An array or structure says why; anything else is a type with
            // no live-value format.
            let untyped: Vec<String> = unwatched
                .iter()
                .filter(|u| u.why.is_none())
                .map(|u| format!("{} ({})", u.path, u.iec_type))
                .collect();
            if !untyped.is_empty() {
                eprint(&format!(
                    "wasmplc-build: note: not watchable yet - {}. The program uses them \
                     normally; their types have no live-value format so far (wasmplc-core/spec/abi.md §6).",
                    untyped.join(", ")
                ));
            }
            for u in &unwatched {
                if let Some(why) = &u.why {
                    eprint(&format!(
                        "wasmplc-build: note: not watchable - {} ({}) holds {why}. The program uses it normally.",
                        u.path, u.iec_type
                    ));
                }
            }
        }

        // SFC sequencer manual-mode exports (spec/debugging.md §2):
        // unconditional like the aux bridge - count 0 without SFC, and
        // scan engine feature-detects via wasmplc_sfc_step_count.
        generate_sfc_bridge(gen_dir).map_err(layout_traceback)?;

        // Symbols BEFORE the C compile since wasmplc-1: extract_symbols'
        // packed_layout is the one algorithm that decides the image shape,
        // and the glue needs its space sizes (pi_layout.h below) to build
        // the packed PI[] array -- same generated-header pattern
        // retain_layout.h/aux_layout.h already use.
        let (pi_symbols, pi_size, pi_spaces) = extract_symbols(gen_dir).map_err(layout_failure)?;
        let pi_layout = format!(
            "/* generated by wasmplc-build from matiec_symbols.packed_layout -- the\n \
             * same pass that wrote this module's wasmplc.symbols offsets. */\n\
             #define WASMPLC_PI_I_BYTES {}\n\
             #define WASMPLC_PI_Q_BASE  {}\n\
             #define WASMPLC_PI_M_BASE  {}\n\
             #define WASMPLC_PI_SIZE    {}\n",
            pi_spaces.i_bytes, pi_spaces.q_base, pi_spaces.m_base, pi_spaces.size
        );
        let pi_layout_path = gen_dir.join("pi_layout.h");
        std::fs::write(&pi_layout_path, pi_layout)
            .map_err(|e| Exit::uncaught(os_error_class(&e), os_error_text(&e, &pi_layout_path)))?;

        // What matiec's standard functions leave to the runtime
        // (matiec_glue.c's iec_lib_* wrappers): the math under SQRT/SIN/...
        // from the module kit's libm/, and the formatting under *_TO_STRING
        // from its printf/ - both musl's, for a module with no C library.
        // The linker keeps only what a program calls, so a program using
        // neither gains nothing.
        let libm_dir = modkit_dir().join("libm");
        let printf_dir = modkit_dir().join("printf");
        let libm_sources = glob_suffix(&libm_dir, ".c");
        let printf_sources = glob_suffix(&printf_dir, ".c");
        let mut freestanding_flags: BTreeMap<PathBuf, Vec<String>> = libm_sources
            .iter()
            .map(|src| (src.clone(), vec!["-I".to_owned(), path_text(&libm_dir)]))
            .collect();
        // musl's flag macros shift by `'#'-' '` on purpose; clang's
        // precedence warning is about exactly that, 38 times.
        for src in &printf_sources {
            freestanding_flags.insert(
                src.clone(),
                vec![
                    "-I".to_owned(),
                    path_text(&printf_dir),
                    "-I".to_owned(),
                    path_text(&libm_dir),
                    "-Wno-shift-op-parentheses".to_owned(),
                ],
            );
        }
        // Where WasmPLC's standard functions differ from matiec's (REAL_TO_
        // STRING's digits - spec/standard-functions.md): into the files that
        // hold the program's code, the ones that #include POUS.c.
        let mut private_flags: BTreeMap<PathBuf, Vec<String>> = BTreeMap::new();
        for src in config_sources
            .iter()
            .cloned()
            .chain([gen_dir.join("task_bridge.c")])
        {
            private_flags.insert(
                src,
                vec!["-include".to_owned(), "matiec_overrides.h".to_owned()],
            );
        }
        let mut sources = vec![
            toolchain_dir().join("matiec_glue.c"),
            gen_dir.join("retain_bridge.c"),
            gen_dir.join("task_bridge.c"),
            gen_dir.join("aux_bridge.c"),
            gen_dir.join("sfc_bridge.c"),
        ];
        sources.extend(config_sources);
        Ok(Compiled {
            sources,
            system_include_dirs: vec![Path::new(&self.lib).join("C")],
            private_flags,
            freestanding_sources: libm_sources.into_iter().chain(printf_sources).collect(),
            freestanding_flags,
            pi_symbols,
            pi_size: pi_size as i64,
            retain_symbols,
            retain_size: retain_size as i64,
            aux_symbols,
            aux_size: aux_size as i64,
            tasks,
            st_debug_files: Vec::new(),
        })
    }
}

impl Iecf {
    pub fn new(args: &Args) -> Result<Self, Exit> {
        let bin = args
            .iecf_bin
            .clone()
            .filter(|b| !b.is_empty())
            .or_else(|| {
                std::env::var("WASMPLC_IECF_BIN")
                    .ok()
                    .filter(|b| !b.is_empty())
            })
            .or_else(|| super::aot::which("iecf").map(|p| path_text(&p)));
        let Some(bin) = bin.filter(|b| Path::new(b).exists()) else {
            return Err(Exit::message(
                "wasmplc-build: iecf binary not found - pass --iecf-bin, set WASMPLC_IECF_BIN \
                 (`[toolchain] iecf_bin`), or put `iecf` on the PATH (wasmplc-toolchain/wasmplc-build/IECF.md)",
            ));
        };
        Ok(Iecf {
            bin,
            extensions: iecf_extensions(&args.iecf_extension),
            tick_us: 0,
            py_divisors: Vec::new(),
            py_paths: Vec::new(),
        })
    }

    /// Each extension named is one this iecf has, or the build is
    /// refused with iecf's own list of them - asked of an empty file.
    pub fn check_extensions(&self) -> Result<(), Exit> {
        for name in &self.extensions {
            let tmp = tempfile::tempdir().map_err(|e| Exit::uncaught(os_error_class(&e), e))?;
            let empty = tmp.path().join("empty.st");
            std::fs::write(&empty, "").map_err(|e| Exit::uncaught(os_error_class(&e), e))?;
            let out = run_captured(
                OsStr::new(&self.bin),
                &["check", "--extension", name, &path_text(&empty)],
                None,
            )
            .map_err(|e| {
                Exit::uncaught(os_error_class(&e), os_error_text(&e, Path::new(&self.bin)))
            })?;
            drop(tmp);
            if out.returncode != 0 {
                return Err(Exit::message(format!(
                    "wasmplc-build: iecf has no extension {} (`[toolchain] iecf_extensions`, \
                     WASMPLC_IECF_EXTENSIONS):\n{}",
                    str_repr(name),
                    crate::project_io::python_strip(&format!("{}{}", out.stdout, out.stderr))
                )));
            }
        }
        Ok(())
    }

    /// What `iecf --version` says - "iecf 0.0.1". For a person.
    pub fn version(&self) -> String {
        match run_with_timeout(&self.bin, &["--version"], Duration::from_secs(10)) {
            Some((0, stdout, _)) => crate::project_io::python_split(&stdout)
                .last()
                .map_or_else(|| "unknown".to_owned(), |w| (*w).to_owned()),
            _ => "unknown".into(),
        }
    }

    pub fn middle(&mut self, front: &Front) -> Result<Compiled, Exit> {
        let gen_dir = &front.gen_dir;
        let source_path = &front.source_path;
        let out_dir = gen_dir.join("iecf");
        print_flush(&format!("iecf: compiling {}", file_name(&front.source)));
        let mut argv: Vec<String> = vec!["build".into()];
        if front.st_debug {
            argv.push("--debug".into());
        }
        for e in &self.extensions {
            argv.push("--extension".into());
            argv.push(e.clone());
        }
        argv.push("-o".into());
        argv.push(path_text(&out_dir));
        argv.push(path_text(source_path));
        let result = run_captured(OsStr::new(&self.bin), &argv, None).map_err(|e| {
            Exit::uncaught(os_error_class(&e), os_error_text(&e, Path::new(&self.bin)))
        })?;
        let mut diag = format!("{}{}", result.stdout, result.stderr);
        // iecf says `<file>:<line>:<column>: error[E0010]: ...` against the
        // text it read - the assembled copy; said against the files the
        // user has, as matiec's are.
        if front.globals_lines.1 != 0 {
            let globals_name = front
                .globals_file
                .as_deref()
                .map(path_text)
                .unwrap_or_else(|| "None".into());
            diag = remap_diagnostics(
                &diag,
                &path_text(source_path),
                front.globals_lines.0,
                front.globals_lines.1,
                &globals_name,
            );
        }
        diag = diag.replace(&path_text(source_path), &path_text(&front.source));
        if result.returncode != 0 {
            return Err(Exit::message(format!(
                "wasmplc-build: iecf failed to compile {}:\n{diag}",
                path_text(&front.source)
            )));
        }
        let warnings = crate::project_io::python_strip(&diag);
        if !warnings.is_empty() {
            print_flush(warnings);
        }

        let retain_values: Vec<Value> = front
            .py_retain_fields
            .iter()
            .map(|f| Value::Object(retain_field_object(f)))
            .collect();
        let layout = iecf_module::generate(
            &out_dir,
            Some(&front.py_task_names),
            Some(&retain_values),
            if front.st_debug {
                Some(&front.source_map)
            } else {
                None
            },
        )
        .map_err(|e| match e {
            iecf_module::GenerateError::Spec(e) => Exit::message(format!("wasmplc-build: {e}")),
            iecf_module::GenerateError::Io(e) => Exit::uncaught(os_error_class(&e), e),
        })?;
        self.tick_us = layout.tick_us;
        self.py_divisors = layout.py_divisors.clone();
        self.py_paths = front
            .py_retain_fields
            .iter()
            .map(|f| f.path.clone())
            .collect();
        for s in &layout.skipped {
            let why = match s.get("why") {
                Some(Value::String(w)) if !w.is_empty() => w.clone(),
                Some(v) if crate::wasmplc_capabilities::counts_as_true(v) => {
                    crate::wasmplc_capabilities::python_str(v)
                }
                _ => "its type has no live-value format so far (wasmplc-core/spec/abi.md §6)"
                    .to_owned(),
            };
            let text = |key: &str| {
                s.get(key)
                    .map(crate::wasmplc_capabilities::python_str)
                    .unwrap_or_default()
            };
            eprint(&format!(
                "wasmplc-build: note: not watchable - {} ({}): {why}. The program uses it normally.",
                text("path"),
                text("type")
            ));
        }

        // iecf's C calls <math.h> for SQRT, SIN, ... and EXPT, and nothing
        // else of a C library: the same small libm matiec's glue takes,
        // of which the linker keeps what a program calls.
        let libm_dir = modkit_dir().join("libm");
        let libm_sources = glob_suffix(&libm_dir, ".c");
        let program = out_dir.join(format!("{}.c", layout.prefix));
        let glue = toolchain_dir().join("iecf_glue.c");
        // A REAL's SIN, EXP, ... in single precision, sinf and the others
        // from libm here (iecf's docs/c-output.md §1): several times as
        // fast where a device has float instructions and none for a double
        // (an ESP32-S3: a REAL benchmark 333 -> 54.6 ms a scan), and the
        // same on every target, a simulator's and a controller's - the
        // module is one. A result may differ from the double's rounded in
        // its last bit; an LREAL's is in double either way.
        let mut sources = vec![glue.clone(), program.clone()];
        let mut private_flags: BTreeMap<PathBuf, Vec<String>> = BTreeMap::new();
        private_flags.insert(program, vec!["-DIECF_REAL_FLOAT_MATH=1".to_owned()]);
        if front.st_debug && front.py_task_names.is_empty() {
            // The pause: the replay debugger the Python tasks' one is
            // (mpy/eh/wasm_eh_setjmp.c, WASMPLC_PY_DEBUG is its name for
            // "with pause"), without MicroPython: a stop longjmps out of
            // the run, a resume runs it again from a snapshot. A module
            // with Python tasks has it already, and the flags.
            let eh = toolchain_dir().join("mpy").join("eh");
            let pause = [eh.join("wasm_eh_setjmp.c"), eh.join("wasm_eh_sjlj.c")];
            sources.extend(pause.iter().cloned());
            let mut flags = vec![
                "-DWASMPLC_ST_DEBUG=1".to_owned(),
                "-DWASMPLC_PY_DEBUG=1".to_owned(),
                "-DWASMPLC_DBG_REPLAY=1".to_owned(),
                "-I".to_owned(),
                path_text(&eh),
                "-I".to_owned(),
                path_text(&toolchain_dir().join("mpy")),
            ];
            flags.extend(front.exceptions.cflags());
            private_flags.insert(glue, flags.clone());
            for file in pause {
                private_flags.insert(file, flags.clone());
            }
        }
        let tasks = layout
            .tasks
            .iter()
            .map(|t| {
                let mut row = Map::new();
                row.insert("name".into(), Value::from(t.name.clone()));
                row.insert("interval_us".into(), Value::from(t.interval_us));
                row.insert("divisor".into(), Value::from(t.divisor));
                row.insert("priority".into(), Value::from(t.priority));
                row
            })
            .collect();
        Ok(Compiled {
            sources,
            system_include_dirs: vec![out_dir, libm_dir.clone()],
            private_flags,
            freestanding_sources: libm_sources.clone(),
            freestanding_flags: libm_sources
                .iter()
                .map(|src| (src.clone(), vec!["-I".to_owned(), path_text(&libm_dir)]))
                .collect(),
            pi_symbols: layout.pi_symbols,
            pi_size: layout.pi_size,
            retain_symbols: layout.retain_symbols,
            retain_size: layout.retain_size,
            aux_symbols: layout.aux_symbols,
            aux_size: layout.aux_size,
            tasks,
            st_debug_files: layout.debug_files,
        })
    }
}

impl Compiler {
    /// The compiler `--compiler` / `WASMPLC_COMPILER` names, found.
    pub fn new(args: &Args) -> Result<Self, Exit> {
        Ok(match compiler_name(args.compiler.as_deref())?.as_str() {
            "matiec" => Compiler::Matiec(Matiec::new(args)?),
            _ => Compiler::Iecf(Iecf::new(args)?),
        })
    }

    pub fn name(&self) -> &'static str {
        match self {
            Compiler::Matiec(_) => "matiec",
            Compiler::Iecf(_) => "iecf",
        }
    }

    /// THE WASM STACK OF ITS PROGRAMS, in bytes: the bottom of linear memory,
    /// below the program's data. What it costs is RAM: a program takes
    /// whole 64 KB pages, and every KB of stack is a KB its data does not
    /// have before the next page - which on a controller with a small pool
    /// is whether it runs at all (a 140-function-block ST program needed two
    /// pages at 32 KB and one at 8, and the Raspberry Pi Pico runs one).
    ///
    /// Only what a function keeps in memory is on it - a local array, a
    /// STRING, a STRING passed by value; values in registers and function
    /// block instances (static) are not. Measured 2026-12-21, the deepest
    /// byte written over 3,000 scans with random inputs, and the deepest
    /// chain of frames in the code (never less): iecf, every example 0-512
    /// bytes (demo_to_string 512), an 8,800-line program 0, function blocks
    /// nested 40 deep 0, STRING operations 1,040, a 20-deep chain of
    /// functions passing STRINGs 4,080. 8 KB is twice that.
    ///
    /// matiec keeps 32 KB: it gives every STRING temporary of a function a
    /// slot of its own (demo_to_string needs 8,334 bytes and faults in 8 KB),
    /// and nothing is sized for it - it builds for comparison and
    /// benchmarks (wasmplc-compare), the engineering server builds with iecf.
    ///
    /// A program that needs more faults cleanly: the stack runs off address
    /// 0 and the load or the scan traps "out of bounds memory access"; the
    /// controller keeps the program it had. A function with a local array
    /// larger than about 7 KB needs more than iecf's stack.
    pub fn stack_bytes(&self) -> u32 {
        match self {
            Compiler::Matiec(_) => 32 * 1024,
            Compiler::Iecf(_) => 8 * 1024,
        }
    }

    pub fn version(&self) -> String {
        match self {
            Compiler::Matiec(m) => m.version(),
            Compiler::Iecf(i) => i.version(),
        }
    }

    /// iecf's extensions: none of matiec's.
    pub fn extensions(&self) -> Vec<String> {
        match self {
            Compiler::Matiec(_) => Vec::new(),
            Compiler::Iecf(i) => i.extensions.clone(),
        }
    }

    /// matiec's grammar wants a PROGRAM in every RESOURCE: a project
    /// that is all Python gets a reserved idle one (py_tasks). A RESOURCE
    /// whose every task is Python's builds as it is under iecf.
    pub fn needs_a_program(&self) -> bool {
        matches!(self, Compiler::Matiec(_))
    }

    /// `iecf build --debug` calls a hook before each statement; matiec has
    /// none: ST does not stop under matiec.
    pub fn steps_st(&self) -> bool {
        matches!(self, Compiler::Iecf(_))
    }

    pub fn middle(&mut self, front: &Front) -> Result<Compiled, Exit> {
        match self {
            Compiler::Matiec(m) => m.middle(front),
            Compiler::Iecf(i) => i.middle(front),
        }
    }

    /// Where the symbols leave the toolchain. matiec's paths begin with
    /// the configuration's name; IEC's do not (wasmplc-core/spec/abi.md
    /// §4). iecf's paths are IEC's already; Python's RETAIN keys were named
    /// with the configuration in front, as the bridge finds them: without
    /// it, as every other path.
    pub fn leaving(&self, symbols: &[Object]) -> Vec<Object> {
        match self {
            Compiler::Matiec(_) => iec_paths(symbols),
            Compiler::Iecf(i) => symbols
                .iter()
                .map(|s| {
                    let path = s.get("path").and_then(Value::as_str).unwrap_or_default();
                    if i.py_paths.iter().any(|p| p == path) {
                        let mut renamed = s.clone();
                        let rest = path.split_once('.').map_or("", |(_, r)| r).to_owned();
                        renamed.insert("path".into(), Value::from(rest));
                        renamed
                    } else {
                        s.clone()
                    }
                })
                .collect(),
        }
    }

    /// The tick in microseconds and every Python TASK's divisor of it.
    /// matiec's: its own common ticktime and its own gating assignments,
    /// read from its C. iecf's: the glue's tick, the greatest common
    /// divisor of every TASK's interval in iecf's table - Python's are
    /// there, with no program.
    pub fn time_base(&self, gen_dir: &Path) -> Result<(i64, BTreeMap<String, i64>), LayoutError> {
        match self {
            Compiler::Matiec(_) => {
                let tick = common_ticktime_us(gen_dir)?;
                let divisors = gate_divisors(gen_dir)?;
                Ok((
                    tick as i64,
                    divisors.into_iter().map(|(k, v)| (k, v as i64)).collect(),
                ))
            }
            Compiler::Iecf(i) => Ok((i.tick_us, i.py_divisors.iter().cloned().collect())),
        }
    }
}
