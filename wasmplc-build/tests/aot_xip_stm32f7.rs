//! An STM32F7 artifact runs where it lies (execute in place, 2026-12-20):
//! its code is never patched at load, so it may need none.
//!
//! The same rule as the ESP32-S3's (aot_xtensa.rs), for the Cortex-M7
//! targets that are `--xip`. Which operations a program needs routed through
//! WAMR's table depends on what it does - LREAL arithmetic, 64-bit
//! division, a number printed as text - so the intrinsic set in each
//! target's args is checked against every example program, compiled for
//! real by each compiler and wamrc, and held at zero. `aot_compile` refuses
//! such an artifact too; this finds the operation before a user does.
//!
//! Needs wamrc (any build has the ARM backend); skips without it.

mod support;

use std::path::PathBuf;

use support::{for_each_compiler, run_build, said, toolchain_dir, wamrc_command};
use wasmplc_toolchain::build::{aot_target, aot_text_relocations, wamrc_bin};

/// Examples that build from the .st alone, as in aot_xtensa.rs.
fn standalone_examples() -> Vec<String> {
    let mut found: Vec<String> = std::fs::read_dir(toolchain_dir().join("examples"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "st"))
        .map(|p| p.file_stem().unwrap().to_string_lossy().into_owned())
        .filter(|stem| !["demo_globals", "demo_io", "demo_py"].contains(&stem.as_str()))
        .collect();
    found.sort();
    found
}

#[test]
fn test_example_has_no_text_relocations_for_the_stm32f7() {
    let Some(wamrc) = wamrc_bin() else {
        eprintln!("skipped: needs wamrc");
        return;
    };
    let targets = ["stm32f7_fpu", "stm32f7_vfp"];
    for target in targets {
        assert!(
            aot_target(target).unwrap().args.contains(&"--xip"),
            "{target} runs in place: the firmware loads nothing else"
        );
    }
    for example in standalone_examples() {
        for_each_compiler(&[], |compiler| {
            let tmp = tempfile::tempdir().unwrap();
            let wasm: PathBuf = tmp.path().join(format!("{example}.wasm"));
            let mut args: Vec<String> = vec![
                "st".into(),
                toolchain_dir()
                    .join("examples")
                    .join(format!("{example}.st"))
                    .display()
                    .to_string(),
                "-o".into(),
                wasm.display().to_string(),
            ];
            args.extend(compiler.flags.iter().cloned());
            let built = run_build(args, &compiler.environment);
            assert!(built.status.success(), "[{example}] {}", said(&built));
            for target in &targets {
                let aot = tmp.path().join(format!("{example}.{target}.aot"));
                let compiled = wamrc_command(&wamrc)
                    .args(aot_target(target).unwrap().args)
                    .arg("-o")
                    .arg(&aot)
                    .arg(&wasm)
                    .output()
                    .expect("wamrc runs");
                assert!(
                    compiled.status.success(),
                    "[{example} {target}] {}",
                    String::from_utf8_lossy(&compiled.stderr)
                );
                let left = aot_text_relocations(&std::fs::read(&aot).unwrap()).unwrap();
                assert!(
                    left.is_empty(),
                    "{example} would need its {target} code patched for {} - name the operation \
                     in AOT_TARGETS['{target}']'s --enable-builtin-intrinsics",
                    left.join(", ")
                );
            }
        });
    }
}
