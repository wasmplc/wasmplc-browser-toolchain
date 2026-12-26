//! C to wasm32: every C file of a module compiled by zig's clang, in
//! parallel, and linked (build.py's `compile_wasm` and what it uses).

use std::collections::{BTreeMap, HashSet};
use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};

use sha2::{Digest, Sha256};
use wasmplc_modkit::python_text::str_repr;
use wasmplc_modkit::wasm_cc;

use super::python_behaviour::{print_flush, return_code, run_checked, universal_newlines, Exit};

/// zig's clang for a module with no imports, at the pinned version
/// (wasm_cc; DEVELOPMENT.md "Why zig, pinned").
pub fn find_wasm_compiler() -> Result<Vec<OsString>, Exit> {
    wasm_cc::zig_cc("wasm32-freestanding").map_err(|e| Exit::message(format!("wasmplc-build: {e}")))
}

/// The Python path compiles everything wasm32-wasi: MicroPython needs
/// real libc headers (string/stdio/alloca), which zig ships.
pub fn find_wasi_compiler() -> Result<Vec<OsString>, Exit> {
    wasm_cc::zig_cc("wasm32-wasi").map_err(|e| Exit::message(format!("wasmplc-build: {e}")))
}

/// The wasm features a program module may use, NAMED from the MVP up
/// rather than left to the compiler's default CPU. Every WasmPLC runtime
/// has these: they are what modules always had, minus one.
///
/// The one is REFERENCE TYPES (and LLVM 20's `call-indirect-overlong`,
/// which the default CPU carries beside it and which encodes the same
/// thing on its own). With them, every `call_indirect` writes its table
/// index as a 5-byte padded LEB, and a runtime built without reference
/// types refuses the module. The ESP32 firmwares' WAMR is built so
/// (WAMR_BUILD_REF_TYPES off, its default): "AOT module load failed:
/// reference types is not enabled in this build", on the first program
/// with a function pointer in it - musl's printf, behind every
/// *_TO_STRING (bench, 2026-10-04). C never uses a reference type, so
/// nothing is lost. Subtracting them did not work on zig 0.16 (it still
/// padded the index); naming what is wanted does.
pub const WASM_FEATURES: [&str; 5] = [
    "bulk-memory",
    "sign-ext",
    "mutable-globals",
    "nontrapping-fptoint",
    "multivalue",
];

/// WASM_FEATURES in zig's spelling: `-mcpu=mvp+a+b`, underscores for
/// hyphens.
pub fn wasm_feature_flags() -> Vec<String> {
    let features: Vec<String> = WASM_FEATURES.iter().map(|f| f.replace('-', "_")).collect();
    vec![format!("-mcpu=mvp+{}", features.join("+"))]
}

/// How many C compilers one build runs at once: `WASMPLC_COMPILE_JOBS`,
/// else the CPUs this process may use. Each is a clang of 60-80 MB, so on
/// a small server this, times the builds at once
/// (`WASMPLC_BUILD_CONCURRENCY`), is what a build costs in memory.
///
/// The CPUs it MAY USE, not the machine's: in a container or a pinned
/// service given two of sixteen, sixteen compilers took sixteen times the
/// memory to share two cores. (Not `available_parallelism`, which also
/// reads cgroup quotas: the Python asked the affinity mask alone.)
pub fn compile_jobs() -> Result<usize, Exit> {
    let asked = std::env::var("WASMPLC_COMPILE_JOBS").unwrap_or_default();
    let asked = crate::project_io::python_strip(&asked);
    if !asked.is_empty() {
        return match crate::wasmplc_capabilities::python_int_of_text(asked) {
            Some(n) => Ok(n.max(1) as usize),
            None => Err(Exit::message(format!(
                "wasmplc-build: WASMPLC_COMPILE_JOBS={} is not a number",
                str_repr(asked)
            ))),
        };
    }
    Ok(cpus_this_process_may_use().max(1))
}

/// WASI (the browser) has one thread: the compiles are one after another.
#[cfg(target_os = "wasi")]
fn cpus_this_process_may_use() -> usize {
    1
}

#[cfg(not(target_os = "wasi"))]
fn cpus_this_process_may_use() -> usize {
    // SAFETY: a cpu_set_t is plain data; sched_getaffinity fills it.
    unsafe {
        let mut set: libc::cpu_set_t = std::mem::zeroed();
        if libc::sched_getaffinity(0, std::mem::size_of::<libc::cpu_set_t>(), &mut set) == 0 {
            return libc::CPU_COUNT(&set) as usize;
        }
    }
    std::thread::available_parallelism().map_or(1, |n| n.get())
}

/// Where compiled reusable sources are kept: under the build's cache
/// (`XDG_CACHE_HOME`, which the server's sandbox sets to the
/// organization's own - `sandbox.cache_dir`), else `~/.cache`. None
/// where it cannot be made: then everything is compiled, as before.
pub fn reused_objects_dir() -> Option<PathBuf> {
    let base = match std::env::var_os("XDG_CACHE_HOME").filter(|b| !b.is_empty()) {
        Some(base) => PathBuf::from(base),
        None => home_dir().join(".cache"),
    };
    let path = base.join("wasmplc").join("reused-objects");
    std::fs::create_dir_all(&path).ok()?;
    Some(path)
}

/// `os.path.expanduser("~")`: `$HOME`, else the password database's.
fn home_dir() -> PathBuf {
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home);
    }
    // SAFETY: getpwuid returns a pointer into static storage or null.
    #[cfg(unix)]
    unsafe {
        let entry = libc::getpwuid(libc::getuid());
        if !entry.is_null() && !(*entry).pw_dir.is_null() {
            let dir = std::ffi::CStr::from_ptr((*entry).pw_dir);
            return PathBuf::from(dir.to_string_lossy().into_owned());
        }
    }
    PathBuf::from("~")
}

/// A directory of kept objects somebody else made, read and never
/// written: `WASMPLC_SHARED_OBJECTS_DIR`. The server makes one of its own
/// with a build of its own program, and gives it to every organization's
/// build to read - so an organization's first build does not compile the
/// library either, and no build can put an object where another
/// organization's finds it. Looked in before the build's own.
pub fn shared_objects_dir() -> Option<PathBuf> {
    let named = std::env::var_os("WASMPLC_SHARED_OBJECTS_DIR").filter(|n| !n.is_empty())?;
    let path = PathBuf::from(named);
    path.is_dir().then_some(path)
}

/// Everything a reusable source's object depends on: the compiler and
/// its version, the flags, the source, and every header under the
/// directories its own flags name, their subdirectories included (the
/// MicroPython VM's `#include "py/obj.h"` is one below its `-I`).
pub fn reused_object_key(
    compiler: &[OsString],
    cflags: &[String],
    own: &[String],
    source: &Path,
) -> std::io::Result<String> {
    object_key(&mut HeaderDigests::new(), compiler, cflags, own, source)
}

/// Each `-I` directory's headers, digested once per build however many
/// sources name it (the VM's ~145 files name the same few).
type HeaderDigests = std::collections::HashMap<PathBuf, [u8; 32]>;

/// One digest of every `.h` under `dir`, by its path below `dir` and its
/// bytes, in path order.
fn header_digest(dir: &Path) -> std::io::Result<[u8; 32]> {
    fn walk(dir: &Path, found: &mut Vec<PathBuf>, depth: usize) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.filter_map(Result::ok) {
            let path = entry.path();
            if path.is_dir() {
                if depth < 64 {
                    walk(&path, found, depth + 1);
                }
            } else if path.extension().is_some_and(|e| e == "h") {
                found.push(path);
            }
        }
    }
    let mut headers = Vec::new();
    walk(dir, &mut headers, 0);
    headers.sort();
    let mut digest = Sha256::new();
    for header in headers {
        let below = header.strip_prefix(dir).unwrap_or(&header);
        digest.update(below.as_os_str().as_encoded_bytes());
        digest.update(b"\0");
        digest.update(std::fs::read(&header)?);
    }
    Ok(digest.finalize().into())
}

fn object_key(
    header_digests: &mut HeaderDigests,
    compiler: &[OsString],
    cflags: &[String],
    own: &[String],
    source: &Path,
) -> std::io::Result<String> {
    let mut digest = Sha256::new();
    let mut part = |bytes: &[u8]| {
        digest.update(bytes);
        digest.update(b"\0");
    };
    part(wasm_cc::ZIG_VERSION.as_bytes());
    for c in compiler {
        part(c.as_encoded_bytes());
    }
    for f in cflags.iter().chain(own) {
        part(f.as_bytes());
    }
    digest.update(std::fs::read(source)?);
    let header_dirs: Vec<PathBuf> = own
        .windows(2)
        .filter(|w| w[0] == "-I")
        .map(|w| PathBuf::from(&w[1]))
        .collect();
    for header_dir in header_dirs {
        let headers = match header_digests.get(&header_dir) {
            Some(d) => *d,
            None => {
                let d = header_digest(&header_dir)?;
                header_digests.insert(header_dir, d);
                d
            }
        };
        digest.update(headers);
    }
    let hex: String = digest
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    Ok(hex[..20].to_owned())
}

/// Keep a compiled object, whole or not at all: another build may be
/// reading the same name.
fn keep_object(obj: &Path, kept: &Path) {
    let Some(dir) = kept.parent() else { return };
    let Ok(bytes) = std::fs::read(obj) else {
        return;
    };
    let Ok(mut part) = tempfile::NamedTempFile::new_in(dir) else {
        return;
    };
    if part.write_all(&bytes).is_err() {
        return;
    }
    let _ = part.persist(kept);
}

/// What one compile of one translation unit gave.
struct UnitResult {
    returncode: i32,
    diagnostics: String,
}

/// `compile_wasm`'s keyword arguments (the Python's defaults are
/// `Default`).
#[derive(Clone, Debug, Default)]
pub struct CompileOptions {
    pub system_include_dirs: Vec<PathBuf>,
    pub wasi: bool,
    pub extra_cflags: Vec<String>,
    pub private_flags: BTreeMap<PathBuf, Vec<String>>,
    pub keep_names: bool,
    pub reusable_sources: Vec<PathBuf>,
    /// The wasm stack of a wasi (Python) module, in bytes; None is 256 KB.
    /// A Python module takes 32 KB (wasm_eh.rs, EH_WASM_STACK).
    pub wasi_stack: Option<u32>,
    /// The wasm stack of a module that links no C library (the IEC
    /// languages, and a C program), in bytes; None is 32 KB. An ST build
    /// takes its compiler's (compilers.rs, `Compiler::stack_bytes`).
    pub stack: Option<u32>,
}

/// WHERE THE MODULE'S STATIC MEMORY ENDS, exported so WAMR can size the
/// linear memory to it (2026-12-21). A module that never grows its memory
/// and exports `__data_end` and `__heap_base` beside `__stack_pointer` gets
/// one page of exactly `__heap_base` bytes (WAMR's
/// WASM_ENABLE_SHRUNK_MEMORY, on by default) where it would get whole 64 KB
/// pages: 80 KB, not 128, for a MicroPython program with a 16 KB heap, on a
/// Raspberry Pi Pico whose pool is 140 KB; 9 KB, not 64, for a small ST
/// program. A module that grows its memory gets no shrink, and has the two
/// taken away again (mod.rs, `heap_bounds_for`).
pub const HEAP_BOUNDS_EXPORTS: &[&str] = &["-Wl,--export=__heap_base", "-Wl,--export=__data_end"];

/// Compile and link a module.
///
/// `reusable_sources` are the ones that do not depend on the program
/// (the vendored libm and printf, the MicroPython VM): each is compiled with its own flags
/// alone and kept ([`reused_objects_dir`]), so a build compiles them once
/// and the next takes them as they are.
///
/// `keep_names` leaves the name section in a module that links no C
/// library (a debug build's: wasm-opt's pass reads it, then strips it; a
/// module with Python tasks always has it).
///
/// `private_flags` gives some sources compiler flags of their own,
/// before the shared ones and seen by them alone - the vendored musl
/// files get their small <math.h>, <string.h>, ... without every other
/// file seeing them.
///
/// wasi=true is the Python-task mode (spec/languages.md §4): zig's
/// wasm32-wasi target, -Os (the size the mixed-module bench measured),
/// -g for the name section (the VM's hot functions are found by NAME,
/// hot_funcs.rs), a reactor exec model with libc, and the wasm stack
/// `wasi_stack` names. The default mode is
/// byte-identical to what it always produced.
pub fn compile_wasm(
    sources: &[PathBuf],
    include_dirs: &[PathBuf],
    out_path: &Path,
    options: &CompileOptions,
) -> Result<(), Exit> {
    let compiler = if options.wasi {
        find_wasi_compiler()?
    } else {
        find_wasm_compiler()?
    };
    let mut include_flags: Vec<String> = include_dirs
        .iter()
        .flat_map(|d| ["-I".to_owned(), d.to_string_lossy().into_owned()])
        .collect();
    // -isystem, not -I: headers we don't own and can't fix. matiec's C
    // runtime (iec_std_functions.h etc.) trips hundreds of clang warnings
    // (-Wvarargs on its ANY_* variadics, -Wparentheses-equality in its FB
    // state machines) on every single build - noise that buries any real
    // warning about the *user's* program. clang suppresses warnings whose
    // site is inside a system header; diagnostics for the user's own
    // generated code keep firing.
    include_flags.extend(
        options
            .system_include_dirs
            .iter()
            .flat_map(|d| ["-isystem".to_owned(), d.to_string_lossy().into_owned()]),
    );

    // One compile process per translation unit, then a link - a single
    // driver invocation compiles its TUs sequentially on one core, leaving
    // the rest of a Pi 4 idle for the slowest stage of the whole build.
    // Diagnostics are captured per TU and printed whole on completion so
    // parallel compiles can't interleave their output mid-line.
    let obj_dir = out_path.parent().unwrap_or(Path::new("")).join("obj");
    if let Err(e) = std::fs::create_dir(&obj_dir) {
        if e.kind() != std::io::ErrorKind::AlreadyExists {
            return Err(Exit::uncaught(
                super::python_behaviour::os_error_class(&e),
                super::python_behaviour::os_error_text(&e, &obj_dir),
            ));
        }
    }

    let cflags: Vec<String> = if options.wasi {
        let mut flags: Vec<String> = ["-Os", "-g", "-DNDEBUG"]
            .iter()
            .map(|s| (*s).to_owned())
            .collect();
        flags.extend(options.extra_cflags.iter().cloned());
        flags
    } else {
        let mut flags = vec!["-O2".to_owned()];
        flags.extend(wasm_feature_flags());
        flags
    };

    // Progress line before the C→wasm compile - by far the longest stage on
    // Pi-class hardware (tens of seconds), and clang is silent unless it has
    // a diagnostic. Without this the Workbench's streamed Build tab sits
    // blank for the whole compile.
    let label = format!("zig cc {}", wasm_cc::ZIG_VERSION);
    let reusable: HashSet<&PathBuf> = options.reusable_sources.iter().collect();
    let kept_dir = if reusable.is_empty() {
        None
    } else {
        reused_objects_dir()
    };
    let shared_dir = if reusable.is_empty() {
        None
    } else {
        shared_objects_dir()
    };
    let no_flags: Vec<String> = Vec::new();
    let own_flags = |source: &Path| options.private_flags.get(source).unwrap_or(&no_flags);
    // Where each reusable source's object is written once compiled, and
    // where one already made is: the shared directory's, else its own.
    let mut kept: BTreeMap<PathBuf, PathBuf> = BTreeMap::new();
    let mut made: BTreeMap<PathBuf, PathBuf> = BTreeMap::new();
    if kept_dir.is_some() || shared_dir.is_some() {
        let mut header_digests = HeaderDigests::new();
        // The Python walked a set; which source is first does not matter.
        for source in &options.reusable_sources {
            let key = object_key(
                &mut header_digests,
                &compiler,
                &cflags,
                own_flags(source),
                source,
            )
            .map_err(|e| {
                Exit::uncaught(
                    super::python_behaviour::os_error_class(&e),
                    super::python_behaviour::os_error_text(&e, source),
                )
            })?;
            let name = format!("{}-{key}.o", super::python_behaviour::stem(source));
            if let Some(dir) = &kept_dir {
                kept.insert(source.clone(), dir.join(&name));
            }
            for place in [&shared_dir, &kept_dir].into_iter().flatten() {
                if place.join(&name).exists() {
                    made.insert(source.clone(), place.join(&name));
                    break;
                }
            }
        }
    }
    let reused = sources.iter().filter(|s| made.contains_key(*s)).count();
    let to_compile = sources.len() - reused;
    let jobs = to_compile.min(compile_jobs()?).max(1);
    print_flush(&format!(
        "{label}: compiling {to_compile} C files -> wasm32 ({jobs} jobs){} …",
        if reused > 0 {
            format!(", {reused} reused")
        } else {
            String::new()
        }
    ));

    // Progress heartbeat: a COLD MicroPython build on a Pi 4 compiles
    // ~145 TUs for minutes with (previously) zero output in between -
    // long enough that the build service's liveness window and a
    // browser's patience with a silent response stream both become the
    // failure mode (the "Error in input stream" a broken NDJSON stream
    // surfaces as in Firefox). A line every few completions is progress
    // for the Build tab AND proof of life for everything in between.
    struct Shared {
        next: usize,
        done_count: usize,
        results: Vec<Option<UnitResult>>,
    }
    let state = Arc::new((
        Mutex::new(Shared {
            next: 0,
            done_count: 0,
            results: (0..sources.len()).map(|_| None).collect(),
        }),
        Condvar::new(),
    ));
    let total = sources.len();
    let objects: Vec<PathBuf> = sources
        .iter()
        .enumerate()
        .map(|(index, source)| {
            obj_dir.join(format!(
                "{index:03}_{}.o",
                super::python_behaviour::stem(source)
            ))
        })
        .collect();

    let compile_one = |index: usize| -> UnitResult {
        let source = &sources[index];
        let obj = &objects[index];
        let own = own_flags(source);
        // A reusable source sees its own flags alone, never the program's
        // directories - which is what makes its object the same for every
        // program, and keeping it right.
        let shared: &[String] = if reusable.contains(source) {
            &[]
        } else {
            &include_flags
        };
        if let Some(from) = made.get(source) {
            return match std::fs::copy(from, obj) {
                Ok(_) => UnitResult {
                    returncode: 0,
                    diagnostics: String::new(),
                },
                Err(e) => UnitResult {
                    returncode: 1,
                    diagnostics: super::python_behaviour::os_error_text(&e, from),
                },
            };
        }
        let mut command = wasmplc_modkit::process::Command::new(&compiler[0]);
        command
            .args(&compiler[1..])
            .args(&cflags)
            .arg("-c")
            .args(own)
            .args(shared)
            .arg("-o")
            .arg(obj)
            .arg(source);
        // errors="replace": a diagnostic can echo raw source bytes; a strict
        // decode would turn a compiler error into a UnicodeDecodeError
        // that hides it.
        let result = match command.output() {
            Ok(output) => {
                let stdout =
                    universal_newlines(String::from_utf8_lossy(&output.stdout).into_owned());
                let stderr =
                    universal_newlines(String::from_utf8_lossy(&output.stderr).into_owned());
                UnitResult {
                    returncode: return_code(&output.status),
                    diagnostics: crate::project_io::python_strip(&format!("{stdout}{stderr}"))
                        .to_owned(),
                }
            }
            Err(e) => UnitResult {
                returncode: 1,
                diagnostics: super::python_behaviour::os_error_text(&e, Path::new(&compiler[0])),
            },
        };
        if result.returncode == 0 {
            if let Some(kept_path) = kept.get(source) {
                keep_object(obj, kept_path);
            }
        }
        let (lock, _) = &*state;
        let mut shared_state = lock.lock().unwrap_or_else(|e| e.into_inner());
        shared_state.done_count += 1;
        let done = shared_state.done_count;
        if done % 10 == 0 || done == total {
            print_flush(&format!("{label}: {done}/{total}"));
        }
        result
    };

    let mut failed = false;
    std::thread::scope(|scope| {
        let work = || loop {
            let index = {
                let (lock, _) = &*state;
                let mut shared_state = lock.lock().unwrap_or_else(|e| e.into_inner());
                if shared_state.next >= total {
                    return;
                }
                shared_state.next += 1;
                shared_state.next - 1
            };
            let result = compile_one(index);
            let (lock, ready) = &*state;
            lock.lock().unwrap_or_else(|e| e.into_inner()).results[index] = Some(result);
            ready.notify_all();
        };
        if cfg!(target_os = "wasi") {
            // No threads (the browser): the compiles run here, one after
            // another, before their results are read.
            work();
        } else {
            for _ in 0..jobs {
                scope.spawn(work);
            }
        }
        // The results in the sources' order, each as soon as it is there
        // (the Python's `pool.map`).
        for (index, source) in sources.iter().enumerate() {
            let result = {
                let (lock, ready) = &*state;
                let mut shared_state = lock.lock().unwrap_or_else(|e| e.into_inner());
                loop {
                    if let Some(result) = shared_state.results[index].take() {
                        break result;
                    }
                    shared_state = ready.wait(shared_state).unwrap_or_else(|e| e.into_inner());
                }
            };
            if !result.diagnostics.is_empty() {
                print_flush(&result.diagnostics);
            }
            if result.returncode != 0 {
                failed = true;
                print_flush(&format!(
                    "{label}: {} failed (exit {})",
                    super::python_behaviour::file_name(source),
                    result.returncode
                ));
            }
        }
    });
    if failed {
        return Err(Exit::message(format!("wasmplc-build: {label} failed")));
    }

    let link_flags: Vec<String> = if options.wasi {
        // No --strip-all: the name section must survive to the wasm-opt
        // pass, which finds the VM's hot functions by name (hot_funcs.rs)
        // and strips it afterwards.
        [
            "-lc",
            "-mexec-model=reactor",
            "-Wl,--no-entry",
            "-Wl,--export-dynamic",
        ]
        .iter()
        .map(|s| (*s).to_owned())
        .chain([format!(
            "-Wl,-z,stack-size={}",
            options.wasi_stack.unwrap_or(262144)
        )])
        .chain(HEAP_BOUNDS_EXPORTS.iter().map(|s| (*s).to_owned()))
        .collect()
    } else {
        let mut flags = wasm_feature_flags();
        flags.push("-nostdlib".into());
        flags.push("-Wl,--no-entry".into());
        if !options.keep_names {
            flags.push("-Wl,--strip-all".into());
        }
        flags.push(format!("-Wl,-z,stack-size={}", options.stack.unwrap_or(32768)));
        flags.extend(HEAP_BOUNDS_EXPORTS.iter().map(|s| (*s).to_owned()));
        flags
    };
    let mut argv: Vec<OsString> = compiler.clone();
    argv.extend(link_flags.into_iter().map(OsString::from));
    argv.push("-o".into());
    argv.push(out_path.as_os_str().to_owned());
    argv.extend(objects.iter().map(|o| o.as_os_str().to_owned()));
    run_checked(&argv, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feature_flags_are_zig_s_spelling() {
        assert_eq!(
            wasm_feature_flags(),
            vec!["-mcpu=mvp+bulk_memory+sign_ext+mutable_globals+nontrapping_fptoint+multivalue"]
        );
    }
}
