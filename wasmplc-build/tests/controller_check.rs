//! test_controller_check.py's tests through the build, on the real
//! descriptors (spec/API.md §2): a project names its controller type in
//! wasmplc.json, a controller descriptor declares which buses the BOARD
//! has, and the build says - advisory, never fatal - when the project uses
//! a bus its board lacks.
//!
//! The module-level half of that file (the capability comparison with no
//! build) is in wasmplc_capabilities.rs and capabilities_of_parsed_io_maps.rs.

mod support;

use std::path::{Path, PathBuf};
use std::process::Output;

/// The catalog's controller descriptors (the server's catalog/).
fn controllers() -> PathBuf {
    support::server_dir().join("catalog/controllers")
}

/// A build with the controller check ARMED, which means passing
/// `--controllers-dir`: it has no default any more (build.py, and
/// catalog-editing.md §8.2 for why - a CLI build checking repository files
/// while a server build checked a database row is the same concept in two
/// places, free to disagree). Without it every check below returns at the
/// "no controllers dir" branch, which is how two of these tests came to
/// assert messages they could no longer reach. Pass `controllers_dir:
/// None` to exercise that branch on purpose.
fn build(
    workdir: &Path,
    controller_json: &str,
    compiler: &support::Compiler,
    controllers_dir: Option<&Path>,
) -> Output {
    let project = workdir.join("wasmplc.json");
    std::fs::write(
        &project,
        format!(r#"{{"schema": "wasmplc.project/v0", "controller": {controller_json}}}"#),
    )
    .unwrap();
    let examples = support::toolchain_dir().join("examples");
    let mut args: Vec<std::ffi::OsString> = vec![
        "st".into(),
        examples.join("demo_io.st").into(),
        "-o".into(),
        workdir.join("out.wasm").into(),
    ];
    args.extend(compiler.flags.iter().map(Into::into));
    args.extend([
        "--io-map".into(),
        examples.join("demo_io_map.json").into(),
        "--config".into(),
        project.into(),
    ]);
    if let Some(dir) = controllers_dir {
        args.extend(["--controllers-dir".into(), dir.into()]);
    }
    support::run_build(args, &compiler.environment)
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// demo_io_map uses i2c, so a board that has no i2c is a wrong pairing and
/// the build must say so.
///
/// The descriptor is WRITTEN HERE rather than named from the catalog. This
/// test used to point at `esp32s3-3pddb` on the grounds that it "declares
/// gpio and nothing else" - then that board gained a soldered i2c bus
/// (bench-verified 2026-08-16) and the premise quietly stopped holding. A
/// check about the CHECK should not depend on what a real board grew.
#[test]
fn test_build_warns_for_a_node_that_has_no_i2c() {
    support::for_each_compiler(&[], |compiler| {
        let tmp = tempfile::tempdir().unwrap();
        let controllers = tmp.path().join("controllers");
        std::fs::create_dir(&controllers).unwrap();
        std::fs::write(
            controllers.join("gpio-only.yaml"),
            "type: controller\nschema: wasmplc/v0\n\
             identity:\n\
             \x20 id: gpio-only\n\
             \x20 label: GPIO only\n\
             buses:\n\
             \x20 - kind: gpio\n",
        )
        .unwrap();
        let r = build(tmp.path(), r#""gpio-only""#, compiler, Some(&controllers));
        let err = stderr(&r);
        assert!(r.status.success(), "[{}] {err}", compiler.name); // advisory, never fatal
        assert!(
            err.contains("no driver for i2c"),
            "[{}] {err}",
            compiler.name
        );
        assert!(
            err.contains("deploy"),
            "[{}] it must point at the check that CAN answer for the firmware: {err}",
            compiler.name
        );
    });
}

#[test]
fn test_build_is_silent_for_a_controller_that_has_the_buses() {
    support::for_each_compiler(&[], |compiler| {
        let tmp = tempfile::tempdir().unwrap();
        let r = build(tmp.path(), r#""rpi5""#, compiler, Some(&controllers()));
        let err = stderr(&r);
        assert!(r.status.success(), "[{}] {err}", compiler.name);
        assert!(!err.contains("no driver for"), "[{}] {err}", compiler.name);
    });
}

/// Most projects name none, and that is an ordinary state - not something
/// to nag about on every build.
#[test]
fn test_no_controller_is_not_a_finding() {
    support::for_each_compiler(&[], |compiler| {
        let tmp = tempfile::tempdir().unwrap();
        let r = build(tmp.path(), "null", compiler, Some(&controllers()));
        let err = stderr(&r);
        assert!(r.status.success(), "[{}] {err}", compiler.name);
        // What the controller check says begins one of these two ways; other
        // warnings may name a controller (a board's loss-of-controller state).
        assert!(
            !err.contains("targets controller"),
            "[{}] {err}",
            compiler.name
        );
        assert!(
            !err.contains("warning: controller "),
            "[{}] {err}",
            compiler.name
        );
    });
}

/// `--controllers-dir` has no default, so a build that omits it checks
/// NOTHING - which is fine, and must say so, because the alternative is a
/// green build that never looked.
#[test]
fn test_without_a_controllers_dir_it_says_what_it_skipped() {
    support::for_each_compiler(&[], |compiler| {
        let tmp = tempfile::tempdir().unwrap();
        let r = build(tmp.path(), r#""rpi5""#, compiler, None);
        let err = stderr(&r);
        assert!(r.status.success(), "[{}] {err}", compiler.name);
        assert!(
            err.contains("--controllers-dir"),
            "[{}] it must name the flag that would arm the check: {err}",
            compiler.name
        );
    });
}

/// A catalog that travelled without a descriptor, or a newer id. The check
/// must announce that it did nothing rather than pass silently.
#[test]
fn test_an_unknown_controller_says_it_could_not_check() {
    support::for_each_compiler(&[], |compiler| {
        let tmp = tempfile::tempdir().unwrap();
        let r = build(
            tmp.path(),
            r#""no-such-board""#,
            compiler,
            Some(&controllers()),
        );
        let err = stderr(&r);
        assert!(r.status.success(), "[{}] {err}", compiler.name);
        assert!(
            err.contains("no descriptor for"),
            "[{}] {err}",
            compiler.name
        );
    });
}
