//! test_reused_objects.py's builds, ported: the vendored libm and printf
//! are compiled once and kept (the build's `reusable_sources`): the next
//! build compiles only the program's own files, and its module is the one
//! a build from nothing makes. (Its `compile_jobs` tests are in
//! build_functions.rs.)

mod support;

use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

use regex::bytes::Regex as BytesRegex;
use regex::Regex;
use support::{build_binary, installed_compiler, toolchain_dir};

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

/// demo_to_string.st built to `out` with `cache` as XDG_CACHE_HOME and
/// `shared` as WASMPLC_SHARED_OBJECTS_DIR (unset without one): the module
/// with its build time blanked - the one thing two builds of one program
/// differ in - and what the build printed.
fn build(out: &Path, cache: &Path, iecf_bin: &str, shared: Option<&Path>) -> (Vec<u8>, String) {
    let mut command = Command::new(build_binary());
    command
        .arg("st")
        .arg(toolchain_dir().join("examples").join("demo_to_string.st"))
        .arg("-o")
        .arg(out)
        .args(["--compiler", "iecf", "--iecf-bin", iecf_bin])
        .env("XDG_CACHE_HOME", cache)
        .env_remove("WASMPLC_SHARED_OBJECTS_DIR");
    if let Some(shared) = shared {
        command.env("WASMPLC_SHARED_OBJECTS_DIR", shared);
    }
    let result = command.output().expect("wasmplc-build runs");
    let stdout = String::from_utf8_lossy(&result.stdout).into_owned();
    assert!(
        result.status.success(),
        "{stdout}{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let built = BytesRegex::new(r#""built": "[^"]*""#).unwrap();
    let module = built
        .replace_all(&std::fs::read(out).unwrap(), &b"\"built\": \"\""[..])
        .into_owned();
    (module, stdout)
}

/// How many C files the build said it took as they were kept.
fn reused_count(log: &str) -> Option<u64> {
    let reused = Regex::new(r"compiling (\d+) C files .*, (\d+) reused").unwrap();
    reused
        .captures(log)
        .map(|found| found[2].parse().expect("a count"))
}

fn modified_times(dir: &Path) -> BTreeMap<String, std::time::SystemTime> {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| {
            let entry = entry.unwrap();
            (
                entry.file_name().to_string_lossy().into_owned(),
                entry.metadata().unwrap().modified().unwrap(),
            )
        })
        .collect()
}

#[test]
fn test_a_second_build_reuses_the_library_and_makes_the_same_module() {
    let Some(iecf) = iecf_bin() else { return };
    let tmp = tempfile::tempdir().unwrap();
    let cache = tmp.path().join("cache");
    let (first, first_log) = build(&tmp.path().join("first.wasm"), &cache, &iecf, None);
    let (second, second_log) = build(&tmp.path().join("second.wasm"), &cache, &iecf, None);
    assert!(!first_log.contains("reused"), "{first_log}");
    let reused = reused_count(&second_log).unwrap_or_else(|| panic!("{second_log}"));
    assert!(reused > 30, "libm's files are the ones kept");
    assert!(second == first);
}

#[test]
fn test_a_build_with_nowhere_to_keep_them_compiles_everything() {
    let Some(iecf) = iecf_bin() else { return };
    let tmp = tempfile::tempdir().unwrap();
    let cache = tmp.path().join("cache");
    std::fs::create_dir_all(cache.join("wasmplc")).unwrap();
    std::fs::write(cache.join("wasmplc").join("reused-objects"), "").unwrap(); // a file where the folder goes
    let (module, log) = build(&tmp.path().join("out.wasm"), &cache, &iecf, None);
    assert!(!log.contains("reused") && !module.is_empty(), "{log}");
}

// ---- a library somebody else made, read and never written ----

#[test]
fn test_a_first_build_takes_the_library_from_a_shared_directory() {
    // `WASMPLC_SHARED_OBJECTS_DIR`: the server's own, which every
    // organization's build reads - so a build whose own cache is empty
    // compiles the program alone, and makes the module it would have.
    let Some(iecf) = iecf_bin() else { return };
    let tmp = tempfile::tempdir().unwrap();
    let (whole, _) = build(
        &tmp.path().join("whole.wasm"),
        &tmp.path().join("theirs"),
        &iecf,
        None,
    );
    let shared = tmp
        .path()
        .join("theirs")
        .join("wasmplc")
        .join("reused-objects");
    let before = modified_times(&shared);
    std::fs::set_permissions(&shared, std::fs::Permissions::from_mode(0o555)).unwrap();
    let mine = tmp.path().join("mine");
    let outcome = std::panic::catch_unwind(|| {
        build(&tmp.path().join("out.wasm"), &mine, &iecf, Some(&shared))
    });
    std::fs::set_permissions(&shared, std::fs::Permissions::from_mode(0o755)).unwrap();
    let (module, log) = outcome.unwrap_or_else(|panic| std::panic::resume_unwind(panic));
    assert!(reused_count(&log).is_some_and(|n| n > 30), "{log}");
    assert!(module == whole);
    assert_eq!(modified_times(&shared), before, "never written");
    let own = mine.join("wasmplc").join("reused-objects");
    assert!(
        !own.exists() || std::fs::read_dir(&own).unwrap().next().is_none(),
        "nothing it took was made again"
    );
}

#[test]
fn test_a_shared_directory_that_is_not_there_changes_nothing() {
    let Some(iecf) = iecf_bin() else { return };
    let tmp = tempfile::tempdir().unwrap();
    let (module, log) = build(
        &tmp.path().join("out.wasm"),
        &tmp.path().join("cache"),
        &iecf,
        Some(&tmp.path().join("nowhere")),
    );
    assert!(!log.contains("reused") && !module.is_empty(), "{log}");
}

// ---- the MicroPython VM ----

/// demo_py built to `out` with `cache` as XDG_CACHE_HOME (the Python
/// externals from `mpy`), as [`build`] gives it.
fn build_py(
    out: &Path,
    cache: &Path,
    iecf_bin: &str,
    mpy: &[(String, String)],
) -> (Vec<u8>, String) {
    let examples = toolchain_dir().join("examples");
    let mut command = Command::new(build_binary());
    command
        .arg("st")
        .arg(examples.join("demo_py.st"))
        .arg("-o")
        .arg(out)
        .args(["--compiler", "iecf", "--iecf-bin", iecf_bin])
        .arg("--config")
        .arg(examples.join("demo_py.wasmplc.json"))
        .arg("--py")
        .arg(examples.join("demo_py_super.py"))
        .envs(mpy.iter().map(|(k, v)| (k, v)))
        .env("XDG_CACHE_HOME", cache)
        .env_remove("WASMPLC_SHARED_OBJECTS_DIR");
    let result = command.output().expect("wasmplc-build runs");
    let stdout = String::from_utf8_lossy(&result.stdout).into_owned();
    assert!(
        result.status.success(),
        "{stdout}{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let built = BytesRegex::new(r#""built": "[^"]*""#).unwrap();
    let module = built
        .replace_all(&std::fs::read(out).unwrap(), &b"\"built\": \"\""[..])
        .into_owned();
    (module, stdout)
}

#[test]
fn test_a_second_python_build_reuses_the_vm_and_makes_the_same_module() {
    // The VM is the same for every program: the next build compiles the
    // bridge (and the program's own C) alone.
    let Some(iecf) = iecf_bin() else { return };
    let mpy = match support::mpy_environment() {
        Ok(mpy) => mpy,
        Err(why) => {
            eprintln!("skipped: {why}");
            return;
        }
    };
    let tmp = tempfile::tempdir().unwrap();
    let cache = tmp.path().join("cache");
    let (first, first_log) = build_py(&tmp.path().join("first.wasm"), &cache, &iecf, &mpy);
    let (second, second_log) = build_py(&tmp.path().join("second.wasm"), &cache, &iecf, &mpy);
    assert!(!first_log.contains("reused"), "{first_log}");
    let reused = reused_count(&second_log).unwrap_or_else(|| panic!("{second_log}"));
    assert!(
        reused > 100,
        "the VM's files are the ones kept: {second_log}"
    );
    let compiled: u64 = Regex::new(r"compiling (\d+) C files")
        .unwrap()
        .captures(&second_log)
        .map(|c| c[1].parse().unwrap())
        .unwrap();
    assert!(compiled < 10, "the program's own files alone: {second_log}");
    assert!(second == first);
}
