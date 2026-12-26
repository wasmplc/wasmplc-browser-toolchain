//! test_compiler_setting.py, ported: the compiler setting
//! (wasmplc-core/spec/abi-revision.md §11, step 3) - `--compiler`, else
//! WASMPLC_COMPILER, else iecf - and the seam in the build that a second
//! compiler goes behind.

mod support;

use std::path::Path;
use std::process::{Command, Output};

use support::{build_binary, installed_compiler, isolated_cache_home, matiec_paths, toolchain_dir};

/// demo_switch.st built to `dir`/out.wasm with `flags`, WASMPLC_COMPILER
/// set to `compiler_environment` or unset, matiec's paths given when
/// asked. `unset` names more variables the build must not see.
fn build(
    dir: &Path,
    flags: &[&str],
    compiler_environment: Option<&str>,
    with_matiec_paths: bool,
    unset: &[&str],
) -> Output {
    let mut command = Command::new(build_binary());
    command
        .arg("st")
        .arg(toolchain_dir().join("examples").join("demo_switch.st"))
        .arg("-o")
        .arg(dir.join("out.wasm"))
        .args(flags)
        .env("XDG_CACHE_HOME", isolated_cache_home())
        .env_remove("WASMPLC_COMPILER");
    if let Some(compiler) = compiler_environment {
        command.env("WASMPLC_COMPILER", compiler);
    }
    if with_matiec_paths {
        let (bin, lib) = matiec_paths();
        command
            .arg("--matiec-bin")
            .arg(bin.expect("matiec's binary"))
            .arg("--matiec-lib")
            .arg(lib.expect("matiec's lib/"));
    }
    for name in unset {
        command.env_remove(name);
    }
    command.output().expect("wasmplc-build runs")
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// iecf's binary, or why not (the `iecf_bin` fixture).
fn iecf_bin() -> Option<String> {
    match installed_compiler("iecf") {
        Ok(iecf) => Some(iecf.flags[3].clone()),
        Err(why) => {
            eprintln!("skipped: {why}");
            None
        }
    }
}

/// Whether matiec is installed, saying so when not (the `matiec_paths`
/// fixture).
fn matiec_installed() -> bool {
    match installed_compiler("matiec") {
        Ok(_) => true,
        Err(why) => {
            eprintln!("skipped: {why}");
            false
        }
    }
}

#[test]
fn test_iecf_is_the_compiler_when_nothing_says() {
    let Some(iecf) = iecf_bin() else { return };
    let tmp = tempfile::tempdir().unwrap();
    let r = build(tmp.path(), &["--iecf-bin", &iecf], None, false, &[]);
    assert!(r.status.success(), "{}", stderr(&r));
    assert!(stdout(&r).contains("(compiled by iecf)"), "{}", stdout(&r));
}

#[test]
fn test_the_environment_names_the_compiler() {
    if !matiec_installed() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let r = build(tmp.path(), &[], Some("matiec"), true, &[]);
    assert!(r.status.success(), "{}", stderr(&r));
    // Case and spaces as a person types them into a config file.
    let r = build(tmp.path(), &[], Some(" Matiec "), true, &[]);
    assert!(r.status.success(), "{}", stderr(&r));
}

#[test]
fn test_the_environment_selects_iecf() {
    // Needs no matiec: nothing of it is looked for.
    let Some(iecf) = iecf_bin() else { return };
    let tmp = tempfile::tempdir().unwrap();
    let r = build(tmp.path(), &["--iecf-bin", &iecf], Some("iecf"), false, &[]);
    assert!(r.status.success(), "{}", stderr(&r));
    assert!(stdout(&r).contains("(compiled by iecf)"), "{}", stdout(&r));
}

#[test]
fn test_iecf_that_is_not_there_is_said_first() {
    let tmp = tempfile::tempdir().unwrap();
    let missing = tmp.path().join("no-such-iecf").display().to_string();
    let r = build(
        tmp.path(),
        &["--iecf-bin", &missing],
        Some("iecf"),
        false,
        &["WASMPLC_IECF_BIN"],
    );
    assert!(!r.status.success());
    assert!(
        stderr(&r).contains("iecf binary not found"),
        "{}",
        stderr(&r)
    );
    assert!(
        !stderr(&r).contains("matiec binary not found"),
        "{}",
        stderr(&r)
    );
    assert!(!tmp.path().join("out.wasm").exists());
}

#[test]
fn test_the_flag_wins_over_the_environment() {
    if !matiec_installed() {
        return;
    }
    let Some(iecf) = iecf_bin() else { return };
    let tmp = tempfile::tempdir().unwrap();
    let r = build(
        tmp.path(),
        &["--compiler", "matiec"],
        Some("iecf"),
        true,
        &[],
    );
    assert!(r.status.success(), "{}", stderr(&r));
    assert!(
        stdout(&r).contains("(compiled by matiec)"),
        "{}",
        stdout(&r)
    );
    let r = build(
        tmp.path(),
        &["--compiler", "iecf", "--iecf-bin", &iecf],
        Some("matiec"),
        true,
        &[],
    );
    assert!(r.status.success(), "{}", stderr(&r));
    assert!(stdout(&r).contains("(compiled by iecf)"), "{}", stdout(&r));
}

#[test]
fn test_an_unknown_compiler_is_named_with_the_ones_there_are() {
    let tmp = tempfile::tempdir().unwrap();
    let r = build(tmp.path(), &[], Some("codesys"), false, &[]);
    assert!(!r.status.success());
    assert!(
        stderr(&r).contains("unknown compiler 'codesys'"),
        "{}",
        stderr(&r)
    );
    assert!(stderr(&r).contains("matiec, iecf"), "{}", stderr(&r));
}
