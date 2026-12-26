//! What the toolchain's integration tests share - the Python suite's
//! conftest.py and compiled.py, in Rust. Each test file takes it with
//! `mod support;` and uses what it needs (hence the `dead_code` allow:
//! no one file uses all of it).
//!
//! THE COMPILER A TEST BUILDS WITH, ONE RUN PER COMPILER INSTALLED: a test
//! of what a program does holds for every compiler, or it is a test of one
//! compiler and says so in its name ([`for_each_compiler`]). What a build
//! is told of its compiler goes on its own command line and environment,
//! never into this process's environment: the tests of one binary run in
//! parallel threads, and a variable set by one would be read by another.
#![allow(dead_code)]

use std::ffi::OsString;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;

use serde_json::Value;
use wasmplc_modkit::wasm_sections::read_custom_section;

/// The toolchain's folder (toolchain/), where the examples are.
pub fn toolchain_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// The folder the repositories sit in, side by side.
pub fn repos_dir() -> PathBuf {
    toolchain_dir()
        .parent()
        .and_then(Path::parent)
        .expect("wasmplc-build/ is two folders below the repositories")
        .to_path_buf()
}

/// The engineering server's checkout, whose catalog the tests read:
/// `WASMPLC_SERVER_DIR`, or `wasmplc-server` beside this repository.
pub fn server_dir() -> PathBuf {
    std::env::var_os("WASMPLC_SERVER_DIR")
        .filter(|named| !named.is_empty())
        .map_or_else(|| repos_dir().join("wasmplc-server"), PathBuf::from)
}

/// `wasmplc-build`, the binary under test - built by cargo for the tests.
pub fn build_binary() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_wasmplc-build"))
}

/// `wamrc`, or one built to WebAssembly by its runner, which a build of the
/// workspace leaves beside `wasmplc-build`.
#[allow(dead_code)]
pub fn wamrc_command(wamrc: &str) -> Command {
    let binary = build_binary();
    let folder = binary.parent().expect("a folder");
    let command = wasmplc_toolchain::build::wasm_tool::command_of(wamrc, folder);
    let mut started = Command::new(&command[0]);
    started.args(&command[1..]);
    started
}

/// The scan engine the built programs run on. Not built is a failure that
/// says how, never a skip: a toolchain suite that skips its running half
/// passes having run nothing.
pub fn scan_engine_binary() -> PathBuf {
    // WASMPLC_TEST_SCAN_ENGINE: another build of it (a scratch build, not
    // the one in wasmplc-runtime-linux).
    if let Some(named) = std::env::var_os("WASMPLC_TEST_SCAN_ENGINE").filter(|v| !v.is_empty()) {
        return PathBuf::from(named);
    }
    let binary = repos_dir()
        .join("wasmplc-runtime-linux")
        .join("scan_engine");
    assert!(
        binary.is_file(),
        "{} is not built - run wasmplc-runtime-linux/build.sh first",
        binary.display()
    );
    binary
}

/// The cache the builds of the tests keep their objects in (build's
/// reused objects), never the developer's real ~/.cache: one folder in
/// cargo's own target (`CARGO_TARGET_TMPDIR`), shared by every test
/// binary and every run. What is kept is keyed by what was compiled, not
/// by which test asked, so sharing it is safe - and a folder made fresh
/// for each run, never deleted, left about 120 MB in /tmp a run.
pub fn isolated_cache_home() -> &'static Path {
    static CACHE: OnceLock<PathBuf> = OnceLock::new();
    CACHE.get_or_init(|| {
        let cache = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("toolchain-tests-cache");
        std::fs::create_dir_all(&cache).expect("the tests' cache folder");
        cache
    })
}

/// An IEC compiler a test builds with: its name, what `wasmplc-build` is
/// told of it on its command line (`flags`), and in its environment
/// (`environment`: for the builds that read it, as plctest's do).
#[derive(Clone, Debug)]
pub struct Compiler {
    pub name: &'static str,
    pub flags: Vec<String>,
    pub environment: Vec<(String, String)>,
}

/// Every compiler the toolchain has, in the order a test runs on them.
pub const COMPILERS: [&str; 2] = ["iecf", "matiec"];

/// matiec's binary and library from the environment, as build's
/// `matiec_env` reads them: `WASMPLC_MATIEC_DIR` (the checkout: `iec2c`
/// at its top, `lib/` beside it), the `_BIN`/`_LIB` pair winning.
pub fn matiec_paths() -> (Option<String>, Option<String>) {
    let dir = std::env::var("WASMPLC_MATIEC_DIR").ok();
    let bin = std::env::var("WASMPLC_MATIEC_BIN")
        .ok()
        .or_else(|| dir.as_ref().map(|d| format!("{d}/iec2c")));
    let lib = std::env::var("WASMPLC_MATIEC_LIB")
        .ok()
        .or_else(|| dir.as_ref().map(|d| format!("{d}/lib")));
    (bin, lib)
}

fn on_path(name: &str) -> Option<String> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(name))
        .find(|candidate| candidate.is_file())
        .map(|found| found.to_string_lossy().into_owned())
}

/// `name` as this machine has it, or why not (wasmplc-toolchain/wasmplc-build/IECF.md,
/// wasmplc-toolchain/wasmplc-build/MATIEC.md) - the one skip the suite has, as the Python
/// suite's: a compiler that is not installed.
pub fn installed_compiler(name: &'static str) -> Result<Compiler, String> {
    match name {
        "iecf" => {
            let path = std::env::var("WASMPLC_IECF_BIN")
                .ok()
                .filter(|p| !p.is_empty())
                .or_else(|| on_path("iecf"))
                .filter(|p| Path::new(p).exists())
                .ok_or("iecf not configured (WASMPLC_IECF_BIN / PATH) - see wasmplc-toolchain/wasmplc-build/IECF.md")?;
            Ok(Compiler {
                name,
                flags: vec![
                    "--compiler".into(),
                    "iecf".into(),
                    "--iecf-bin".into(),
                    path.clone(),
                ],
                environment: vec![
                    ("WASMPLC_COMPILER".into(), "iecf".into()),
                    ("WASMPLC_IECF_BIN".into(), path),
                ],
            })
        }
        "matiec" => {
            let (bin, lib) = matiec_paths();
            let bin = bin
                .filter(|b| Path::new(b).exists())
                .ok_or("matiec not configured (WASMPLC_MATIEC_DIR) - see wasmplc-toolchain/wasmplc-build/MATIEC.md")?;
            let lib = lib
                .filter(|l| Path::new(l).is_dir())
                .ok_or("matiec lib/ not found (WASMPLC_MATIEC_DIR/_LIB)")?;
            Ok(Compiler {
                name,
                flags: vec![
                    "--compiler".into(),
                    "matiec".into(),
                    "--matiec-bin".into(),
                    bin,
                    "--matiec-lib".into(),
                    lib,
                ],
                environment: vec![("WASMPLC_COMPILER".into(), "matiec".into())],
            })
        }
        other => panic!("no compiler {other}"),
    }
}

/// Runs `body` once for every installed compiler, saying which it skips.
///
/// `departs` lists `(compiler, why)`: what the test asserts is IEC
/// 61131-3 Ed.3's answer, or the ABI's (wasmplc-core/spec/abi.md), and
/// that compiler gives another. With it the test is expected to fail,
/// strictly - a compiler coming into line is noticed, as a test that
/// passes where it departed fails, saying so. A test asserts the
/// standard's answer, never one compiler's.
pub fn for_each_compiler(departs: &[(&str, &str)], body: impl Fn(&Compiler)) {
    for name in COMPILERS {
        let compiler = match installed_compiler(name) {
            Ok(compiler) => compiler,
            Err(why) => {
                eprintln!("[{name}] skipped: {why}");
                continue;
            }
        };
        match departs.iter().find(|(departing, _)| *departing == name) {
            None => body(&compiler),
            Some((_, why)) => {
                let outcome = catch_unwind(AssertUnwindSafe(|| body(&compiler)));
                assert!(
                    outcome.is_err(),
                    "[{name}] was expected to depart ({why}) and now passes: \
                     remove it from `departs`"
                );
                eprintln!("[{name}] departs, as expected: {why}");
            }
        }
    }
}

/// `wasmplc-build` with `args`, with the cache isolated and `environment`
/// added - the build a test asks for, as build.py was run.
pub fn run_build<I, S>(args: I, environment: &[(String, String)]) -> Output
where
    I: IntoIterator<Item = S>,
    S: Into<OsString>,
{
    let mut command = Command::new(build_binary());
    command
        .args(args.into_iter().map(Into::into))
        .env("XDG_CACHE_HOME", isolated_cache_home());
    for (name, value) in environment {
        command.env(name, value);
    }
    command.output().expect("wasmplc-build runs")
}

/// What a build printed, both streams, for an assertion's message.
pub fn said(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

/// `source_text` as workdir/project.st, built to workdir/project.wasm with
/// `compiler` (compiled.py's `build`).
pub fn build(compiler: &Compiler, workdir: &Path, source_text: &str, flags: &[&str]) -> Output {
    let source = workdir.join("project.st");
    std::fs::write(&source, source_text).expect("the source is written");
    let mut args: Vec<OsString> = vec![
        "st".into(),
        source.into_os_string(),
        "-o".into(),
        workdir.join("project.wasm").into_os_string(),
    ];
    args.extend(compiler.flags.iter().map(OsString::from));
    args.extend(flags.iter().map(OsString::from));
    run_build(args, &compiler.environment)
}

/// A custom section of a module, as JSON (wasmplc-core/spec/abi.md §4).
pub fn section_json(module: &[u8], name: &str) -> Value {
    let payload = read_custom_section(module, name)
        .unwrap_or_else(|| panic!("the module has no {name} section"));
    serde_json::from_slice(payload).unwrap_or_else(|why| panic!("{name} is not JSON: {why}"))
}

/// The symbols the built module declares, with their paths as IEC writes
/// them: from the resource on (compiled.py's `symbols`).
pub fn symbols(
    compiler: &Compiler,
    workdir: &Path,
    source_text: &str,
    flags: &[&str],
) -> Vec<Value> {
    let output = build(compiler, workdir, source_text, flags);
    assert!(output.status.success(), "{}", said(&output));
    let module = std::fs::read(workdir.join("project.wasm")).expect("the module was written");
    match section_json(&module, "wasmplc.symbols") {
        Value::Array(items) => items,
        other => panic!("wasmplc.symbols is not a list: {other}"),
    }
}

/// What runs when: each task's name, interval and divisor. Its `priority`
/// is there where the compiler gives it, so a test of the schedule leaves
/// it out (compiled.py's `schedule`).
pub fn schedule(tasks: &[Value]) -> Vec<Value> {
    tasks
        .iter()
        .map(|task| {
            let mut kept = serde_json::Map::new();
            for key in ["name", "interval_us", "divisor"] {
                kept.insert(key.into(), task.get(key).cloned().unwrap_or(Value::Null));
            }
            Value::Object(kept)
        })
        .collect()
}

/// The Python front-end's externals, or why not: mpy-cross, the generated
/// micropython_embed, wasm-opt (conftest's `mpy_env`). Without them a test
/// of a Python task skips, saying so - a green run that skipped them has
/// NOT exercised the Python path.
pub fn mpy_environment() -> Result<Vec<(String, String)>, String> {
    let mpy_dir = std::env::var("WASMPLC_MPY_DIR").ok();
    let mpy_cross = std::env::var("WASMPLC_MPY_CROSS").ok().or_else(|| {
        mpy_dir
            .as_ref()
            .map(|d| format!("{d}/mpy-cross/build/mpy-cross"))
    });
    let mpy_cross = mpy_cross
        .filter(|p| Path::new(p).exists())
        .ok_or("mpy-cross not configured (WASMPLC_MPY_DIR/WASMPLC_MPY_CROSS)")?;
    let embed = std::env::var("WASMPLC_MPY_EMBED_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| toolchain_dir().join("mpy").join("micropython_embed"));
    if !embed.join("py").is_dir() {
        return Err("micropython_embed not generated (make -C wasmplc-toolchain/wasmplc-build/mpy MPY_DIR=...)".into());
    }
    let wasm_opt = std::env::var("WASMPLC_WASM_OPT")
        .ok()
        .or_else(|| on_path("wasm-opt"))
        .ok_or("wasm-opt not configured (WASMPLC_WASM_OPT / PATH)")?;
    Ok(vec![
        ("WASMPLC_MPY_CROSS".into(), mpy_cross),
        (
            "WASMPLC_MPY_EMBED_DIR".into(),
            embed.to_string_lossy().into_owned(),
        ),
        ("WASMPLC_WASM_OPT".into(), wasm_opt),
    ])
}

/// [`symbols`] of `source_text` built in a temporary folder of its own,
/// each symbol as the field map project_io's manifests take
/// (`wasmplc_modkit::gen_layout::Field`).
pub fn compiled_symbol_fields(
    compiler: &Compiler,
    source_text: &str,
) -> Vec<serde_json::Map<String, Value>> {
    let workdir = tempfile::tempdir().expect("a temporary build folder");
    symbols(compiler, workdir.path(), source_text, &[])
        .into_iter()
        .map(|symbol| match symbol {
            Value::Object(fields) => fields,
            other => panic!("a symbol that is no object: {other}"),
        })
        .collect()
}
