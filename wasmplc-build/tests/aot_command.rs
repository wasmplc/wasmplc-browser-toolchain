//! `wasmplc-build aot` and `wasmplc-build aot-targets`: a module compiled
//! ahead of time for a target, and the targets' table - what a check of
//! the server's Native code compiles and names the flags with
//! (conformance/test_a_program_is_compiled_for_its_controller.py), which
//! imported build.py's `aot_compile` and `AOT_TARGETS` while there was one.
//!
//! The compiles need wamrc; without one they are skipped and say so, as
//! the Python's AOT tests were.

mod support;

use std::path::Path;
use std::process::Command;

use serde_json::{json, Value};
use support::{build_binary, said};
use wasmplc_toolchain::build::{aot_compile, wamrc_bin, AOT_TARGETS};

/// (module (func (result f32) f32.const 1 f32.const 2 f32.add)): one
/// single-precision operation, so an STM32F7 FPU target marks its module.
const ONE_FLOAT_ADD: [u8; 36] = [
    0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00, // header
    0x01, 0x05, 0x01, 0x60, 0x00, 0x01, 0x7d, // type section
    0x03, 0x02, 0x01, 0x00, // function section
    0x0a, 0x0f, 0x01, 0x0d, 0x00, 0x43, 0x00, 0x00, 0x80, 0x3f, 0x43, 0x00, 0x00, 0x00, 0x40, 0x92,
    0x0b,
];

fn wasmplc_build(args: &[&str]) -> std::process::Output {
    Command::new(build_binary())
        .args(args)
        .output()
        .expect("wasmplc-build runs")
}

fn text(path: &Path) -> &str {
    path.to_str().expect("a UTF-8 path")
}

#[test]
fn test_the_targets_are_the_tables_in_its_order() {
    let done = wasmplc_build(&["aot-targets"]);
    assert!(done.status.success(), "{}", said(&done));
    let targets: Value = serde_json::from_slice(&done.stdout).expect("JSON");
    let targets = targets.as_array().expect("a list");
    assert_eq!(targets.len(), AOT_TARGETS.len());
    for (said_of, table) in targets.iter().zip(AOT_TARGETS.iter()) {
        assert_eq!(said_of["name"], json!(table.name));
        assert_eq!(said_of["args"], json!(table.args), "{}", table.name);
        assert_eq!(said_of["note"], json!(table.note), "{}", table.name);
        assert_eq!(said_of["arch"], json!(table.arch), "{}", table.name);
        assert_eq!(said_of["icache_bytes"], json!(table.icache_bytes));
        assert_eq!(said_of["doubles_only"], json!(table.doubles_only));
    }
    // What an ARM target marks its module with, by name.
    let stm32f7_vfp = &targets[3];
    assert_eq!(stm32f7_vfp["name"], "stm32f7_vfp");
    assert_eq!(
        stm32f7_vfp["floats"],
        json!({"hard_abi": true, "uses_fpu": true})
    );
    assert_eq!(targets[0]["name"], "host");
    assert_eq!(targets[0]["floats"], Value::Null);
}

#[test]
fn test_a_module_is_compiled_for_each_target_as_a_build_compiles_it() {
    let Some(wamrc) = wamrc_bin() else {
        eprintln!("SKIPPED: no wamrc (WASMPLC_WAMRC_BIN or on PATH)");
        return;
    };
    let folder = tempfile::tempdir().unwrap();
    let wasm = folder.path().join("program.wasm");
    std::fs::write(&wasm, ONE_FLOAT_ADD).unwrap();
    for target in ["host", "esp32s3", "stm32f7_fpu"] {
        let by_command = folder.path().join(format!("{target}.aot"));
        let done = wasmplc_build(&[
            "aot",
            text(&wasm),
            "-o",
            text(&by_command),
            "--aot-target",
            target,
            "--wamrc",
            &wamrc,
        ]);
        assert!(done.status.success(), "{target}: {}", said(&done));
        assert!(
            String::from_utf8_lossy(&done.stdout)
                .contains(&format!("wrote {} (AOT via wamrc)", by_command.display())),
            "{target}: {}",
            said(&done)
        );
        let by_function = folder.path().join(format!("{target}-by-function.aot"));
        assert_eq!(
            aot_compile(&wasm, &by_function, target, true, Some(&wamrc)),
            Ok(true),
            "{target}"
        );
        let compiled = std::fs::read(&by_command).unwrap();
        assert_eq!(&compiled[..4], b"\0aot", "{target}");
        assert_eq!(compiled, std::fs::read(&by_function).unwrap(), "{target}");
    }
}

#[test]
fn test_what_cannot_be_compiled_is_said() {
    let folder = tempfile::tempdir().unwrap();
    let missing = folder.path().join("missing.wasm");
    let out = folder.path().join("out.aot");
    let done = wasmplc_build(&["aot", text(&missing), "-o", text(&out)]);
    assert_eq!(done.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&done.stderr).trim_end(),
        format!("wasmplc-build: {} is not a file", missing.display())
    );

    // No wamrc: none named, none on the PATH.
    let wasm = folder.path().join("program.wasm");
    std::fs::write(&wasm, ONE_FLOAT_ADD).unwrap();
    let done = Command::new(build_binary())
        .args(["aot", text(&wasm), "-o", text(&out)])
        .env("PATH", folder.path())
        .env_remove("WASMPLC_WAMRC_BIN")
        .output()
        .expect("wasmplc-build runs");
    assert_eq!(done.status.code(), Some(1), "{}", said(&done));
    assert!(
        String::from_utf8_lossy(&done.stderr).starts_with("wasmplc-build: no wamrc found - "),
        "{}",
        said(&done)
    );
    assert!(!out.exists());

    let done = wasmplc_build(&["aot", text(&wasm), "-o", text(&out), "--aot-target", "z80"]);
    assert_eq!(done.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&done.stderr).contains(
            "wasmplc-build aot: error: argument --aot-target: invalid choice: 'z80' \
             (choose from esp32s3, host, rp2040, stm32f7_fpu, stm32f7_vfp)"
        ),
        "{}",
        said(&done)
    );
}
