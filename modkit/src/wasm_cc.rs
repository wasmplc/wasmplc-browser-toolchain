//! The one C compiler every wasm module is built with (wasm_cc.py,
//! ported).
//!
//! Every module WasmPLC builds - an ST program (matiec's C or iecf's), a
//! Python task's MicroPython, a hand-written spec module, the HMI's screen
//! drawer - is compiled by zig's clang (`zig cc`), at the one version
//! [`ZIG_VERSION`] names. DEVELOPMENT.md, "Why zig, pinned", says why:
//!
//! - One compiler, one version, everywhere: a project builds to the same
//!   module on a developer's PC, in CI and on every server, so a module, a
//!   benchmark and the AOT code made from it can be compared. A system
//!   clang is whatever the distribution ships, and differs by machine.
//! - It brings what the builds need with it: wasi-libc for MicroPython and
//!   LVGL, compiler-rt for the 64-bit arithmetic of a 32-bit target.
//! - It was needed anyway: Python tasks and the HMI build had no other
//!   compiler. A second one for ST builds only made two kinds of module.
//!
//! The Python ran it as `python -m ziglang`, from the `ziglang` wheel in
//! the Python that ran the build. Without Python, the zig binary is found
//! ([`ZigSearch::from_environment`]), in this order:
//!
//! 1. `$WASMPLC_ZIG`, a zig binary - what an install that ships its own
//!    zig sets, and the way to name any other;
//! 2. `zig` beside the running program (the directory of the toolchain's
//!    binary), where an install that ships zig with the toolchain puts it;
//! 3. a `ziglang` wheel at the pinned version - its binary,
//!    `<site-packages>/ziglang/zig`, runs on its own - the easy way to
//!    get the pinned zig on a developer's machine: in an active
//!    virtualenv, then the user's (`~/.local`) and the system's
//!    (`/usr/local`, `/usr`) Python environments. The server runs no
//!    Python, and its package ships zig beside the toolchain's binary (2);
//! 4. `zig` on PATH.
//!
//! A zig of another version is refused, by name, rather than used: a
//! module built by it would not be the module this tree builds. And none
//! found is an error that says how to get one.
//!
//! # Public API
//!
//! - `pub const ZIG_VERSION: &str` - the pin (scripts read its line with
//!   sed: keep it one line, in that form)
//! - `pub struct WasmCcError` - `Display` is the message: what to install
//! - `pub fn zig_cc(target: &str) -> Result<Vec<OsString>, WasmCcError>` -
//!   the argv prefix `[zig, "cc", "--target=<target>"]`
//! - `pub fn identity() -> serde_json::Value` - `{"name": "zig", "version": ZIG_VERSION}`
//! - `pub fn zig_binary() -> Result<PathBuf, WasmCcError>` - the zig
//!   [`zig_cc`] runs, found once per process
//! - `pub fn zig_version() -> Option<String>` - the version of the first
//!   zig found, pinned or not (the Python's: the installed wheel's)
//! - `pub struct ZigSearch { .. }`, `ZigSearch::from_environment()`,
//!   `pub fn find_zig(search: &ZigSearch) -> Result<PathBuf, WasmCcError>` -
//!   the search, with its places given (for tests, and for a caller that
//!   knows better)

use std::ffi::{OsStr, OsString};
use std::fmt;
use std::path::{Path, PathBuf};
use crate::process::Command;
use std::sync::OnceLock;

use serde_json::{json, Value};

/// The zig every build uses, the one place it is written: scripts read
/// this line (tests/wasm_cc.rs keeps it in their form).
pub const ZIG_VERSION: &str = "0.17.1";

/// No zig, or not the pinned one: what to install, by name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WasmCcError(String);

impl WasmCcError {
    pub fn message(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for WasmCcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for WasmCcError {}

/// Where zig is looked for, in order: see the module doc.
#[derive(Clone, Debug, Default)]
pub struct ZigSearch {
    /// `$WASMPLC_ZIG`: when set, the only place looked at.
    pub named: Option<PathBuf>,
    /// Directories a `zig` binary may sit in, beside the toolchain.
    pub beside: Vec<PathBuf>,
    /// Python environments (prefixes) whose site-packages may hold a
    /// `ziglang` wheel.
    pub python_environments: Vec<PathBuf>,
    /// `$PATH`.
    pub path: Option<OsString>,
}

impl ZigSearch {
    /// The places this process looks in.
    pub fn from_environment() -> Self {
        let set = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty());
        let path = set("PATH");
        let mut python_environments = Vec::new();
        if let Some(venv) = set("VIRTUAL_ENV") {
            python_environments.push(PathBuf::from(venv));
        }
        if let Some(home) = set("HOME") {
            python_environments.push(PathBuf::from(home).join(".local"));
        }
        python_environments.push(PathBuf::from("/usr/local"));
        python_environments.push(PathBuf::from("/usr"));
        let beside = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(Path::to_path_buf))
            .into_iter()
            .collect();
        ZigSearch {
            named: set("WASMPLC_ZIG").map(PathBuf::from),
            beside,
            python_environments,
            path,
        }
    }
}

/// `name` in a directory of `path`, as an executable file.
fn on_the_path(name: &OsStr, path: Option<&OsStr>) -> Option<PathBuf> {
    std::env::split_paths(path?)
        .filter(|dir| !dir.as_os_str().is_empty())
        .map(|dir| dir.join(name))
        .find(|candidate| is_executable(candidate))
}

#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// Without permission bits (WASI): a file is one.
#[cfg(not(unix))]
fn is_executable(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.is_file())
}

/// What `zig version` says, trimmed; None when it does not run.
fn version_of(zig: &Path) -> Option<String> {
    let out = Command::new(zig).arg("version").output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// Every `site-packages` (or Debian's `dist-packages`) of a Python
/// environment: `<env>/lib*/python3*/{site,dist}-packages`.
fn site_packages(environment: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for lib in ["lib", "lib64"] {
        let Ok(entries) = std::fs::read_dir(environment.join(lib)) else {
            continue;
        };
        let mut pythons: Vec<PathBuf> = entries
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("python3"))
            .map(|e| e.path())
            .collect();
        pythons.sort();
        for python in pythons {
            for packages in ["site-packages", "dist-packages"] {
                let dir = python.join(packages);
                if dir.is_dir() {
                    found.push(dir);
                }
            }
        }
    }
    found
}

/// The `ziglang` wheel installed in `site_packages`: its binary and the
/// version its dist-info names - what `importlib.metadata.version
/// ("ziglang")` read, as the Python's zig_version did.
fn ziglang_wheel(site_packages: &Path) -> Option<(PathBuf, String)> {
    let zig = site_packages.join("ziglang").join("zig");
    if !zig.is_file() {
        return None;
    }
    let version = std::fs::read_dir(site_packages)
        .ok()?
        .flatten()
        .find_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            Some(
                name.strip_prefix("ziglang-")?
                    .strip_suffix(".dist-info")?
                    .to_owned(),
            )
        })?;
    Some((zig, version))
}

/// What to do about a missing or refused zig.
fn fix() -> String {
    format!(
        "set WASMPLC_ZIG to a zig {ZIG_VERSION} binary (https://ziglang.org/download/), \
         put one beside wasmplc-build or on PATH, or `pip install ziglang=={ZIG_VERSION}` \
         into an active virtualenv"
    )
}

fn refused(found: &str, where_found: &str) -> WasmCcError {
    WasmCcError(format!(
        "zig {found} is installed ({where_found}), and builds are made with zig {ZIG_VERSION} - {}",
        fix()
    ))
}

/// Each zig the search finds, in order, with its version (None for a
/// `$WASMPLC_ZIG` that does not run) and where it was found, for a
/// message. Stops at the first at the pin; a `$WASMPLC_ZIG` is the only
/// one.
fn candidates(search: &ZigSearch) -> Vec<(PathBuf, Option<String>, String)> {
    let mut found = Vec::new();
    if let Some(zig) = &search.named {
        found.push((
            zig.clone(),
            version_of(zig),
            format!("WASMPLC_ZIG={}", zig.display()),
        ));
        return found;
    }
    let at_pin = |found: &Vec<(PathBuf, Option<String>, String)>| {
        found
            .last()
            .is_some_and(|(_, v, _)| v.as_deref() == Some(ZIG_VERSION))
    };
    for dir in &search.beside {
        let zig = dir.join("zig");
        if is_executable(&zig) {
            if let Some(version) = version_of(&zig) {
                let where_found = zig.display().to_string();
                found.push((zig, Some(version), where_found));
                if at_pin(&found) {
                    return found;
                }
            }
        }
    }
    for environment in &search.python_environments {
        for packages in site_packages(environment) {
            if let Some((zig, version)) = ziglang_wheel(&packages) {
                let where_found = zig.display().to_string();
                found.push((zig, Some(version), where_found));
                if at_pin(&found) {
                    return found;
                }
            }
        }
    }
    if let Some(zig) = on_the_path(OsStr::new("zig"), search.path.as_deref()) {
        if let Some(version) = version_of(&zig) {
            found.push((zig, Some(version), "zig on PATH".to_owned()));
        }
    }
    found
}

/// The zig at [`ZIG_VERSION`] in the places `search` names, or what to
/// install. Of the others found, the one on PATH is named in the error
/// first (a person put it there), else the first.
pub fn find_zig(search: &ZigSearch) -> Result<PathBuf, WasmCcError> {
    let found = candidates(search);
    if let Some(named) = &search.named {
        return match found.into_iter().next().and_then(|(_, v, _)| v) {
            Some(version) if version == ZIG_VERSION => Ok(named.clone()),
            Some(version) => Err(refused(
                &version,
                &format!("WASMPLC_ZIG={}", named.display()),
            )),
            None => Err(WasmCcError(format!(
                "WASMPLC_ZIG={} does not run as a zig - {}",
                named.display(),
                fix()
            ))),
        };
    }
    if let Some((zig, _, _)) = found
        .iter()
        .find(|(_, v, _)| v.as_deref() == Some(ZIG_VERSION))
    {
        return Ok(zig.clone());
    }
    let named_first = found
        .iter()
        .find(|(_, _, w)| w == "zig on PATH")
        .or_else(|| found.first());
    match named_first {
        Some((_, Some(version), where_found)) => Err(refused(version, where_found)),
        _ => Err(WasmCcError(format!(
            "no zig: wasm modules are built with zig {ZIG_VERSION} - {}",
            fix()
        ))),
    }
}

/// The zig [`zig_cc`] runs: found once per process, in the places
/// [`ZigSearch::from_environment`] gives.
pub fn zig_binary() -> Result<PathBuf, WasmCcError> {
    static FOUND: OnceLock<Result<PathBuf, WasmCcError>> = OnceLock::new();
    FOUND
        .get_or_init(|| find_zig(&ZigSearch::from_environment()))
        .clone()
}

/// The version of the first zig found, pinned or not; None when there is
/// none (the Python's: the installed `ziglang` package's version).
pub fn zig_version() -> Option<String> {
    candidates(&ZigSearch::from_environment())
        .into_iter()
        .find_map(|(_, version, _)| version)
}

/// The argv prefix that compiles C for `target` - "wasm32-freestanding"
/// for a module with no imports, "wasm32-wasi" for one with wasi-libc.
pub fn zig_cc(target: &str) -> Result<Vec<OsString>, WasmCcError> {
    Ok(vec![
        zig_binary()?.into_os_string(),
        "cc".into(),
        format!("--target={target}").into(),
    ])
}

/// What compiled a module, for its identity's `toolchain`
/// (wasmplc-core/spec/abi.md §4): for a person, read by nothing that
/// decides.
pub fn identity() -> Value {
    json!({"name": "zig", "version": ZIG_VERSION})
}
