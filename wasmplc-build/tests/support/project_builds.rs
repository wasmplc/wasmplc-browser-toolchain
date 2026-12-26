//! A project built with `wasmplc-build st` as the Python tests built one:
//! `[build.py, "st", <source>, "-o", <out>, *compiler.flags, *rest]` with
//! `env={**os.environ, **mpy_env}` - and the readers those tests share
//! (the `py_globals` listing's `_parse_globals`). Running what was built is
//! scan_run.rs's.
//!
//! Declared by a test file with
//! `#[path = "support/project_builds.rs"] mod project_builds;` beside
//! `mod support;` (hence the `dead_code` allow: no one file uses all of it).
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::path::Path;
use std::process::Output;

use super::support::{mpy_environment, run_build, said, Compiler};

/// `wasmplc-build st <source> -o <out>`, then the compiler's flags, then
/// `rest`, with the compiler's environment and `environment` added.
pub fn build_st(
    compiler: &Compiler,
    source: &Path,
    out: &Path,
    rest: &[&OsStr],
    environment: &[(String, String)],
) -> Output {
    let mut args: Vec<OsString> = vec![
        "st".into(),
        source.as_os_str().to_owned(),
        "-o".into(),
        out.as_os_str().to_owned(),
    ];
    args.extend(compiler.flags.iter().map(OsString::from));
    args.extend(rest.iter().map(|arg| arg.to_os_string()));
    let mut all_environment = compiler.environment.clone();
    all_environment.extend(environment.iter().cloned());
    run_build(args, &all_environment)
}

/// [`build_st`] that must succeed - the Python's `check=True`.
pub fn build_st_checked(
    compiler: &Compiler,
    source: &Path,
    out: &Path,
    rest: &[&OsStr],
    environment: &[(String, String)],
) {
    let output = build_st(compiler, source, out, rest, environment);
    assert!(
        output.status.success(),
        "[{}] the build failed:\n{}",
        compiler.name,
        said(&output)
    );
}

/// The Python front-end's externals, or None having said why the test
/// skips (conftest's `mpy_env` fixture skipping: a run that skipped it
/// has NOT exercised the Python path).
pub fn mpy_environment_or_skip(compiler: &Compiler) -> Option<Vec<(String, String)>> {
    match mpy_environment() {
        Ok(environment) => Some(environment),
        Err(why) => {
            eprintln!("[{}] skipped: {why}", compiler.name);
            None
        }
    }
}

/// A `py_globals` listing, `<file>:<name>=<repr>` a line, by file then
/// name; a line without both separators is left out (`_parse_globals`).
pub fn parse_py_globals(text: &str) -> BTreeMap<String, BTreeMap<String, String>> {
    let mut out: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    for line in text.lines() {
        let Some(colon) = line.find(':').filter(|&c| c > 0) else {
            continue;
        };
        let Some(equals) = line[colon + 1..].find('=').map(|e| e + colon + 1) else {
            continue;
        };
        out.entry(line[..colon].to_owned()).or_default().insert(
            line[colon + 1..equals].to_owned(),
            line[equals + 1..].to_owned(),
        );
    }
    out
}

/// What a build wrote to stderr.
pub fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}
