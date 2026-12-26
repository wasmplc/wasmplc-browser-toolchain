//! test_aot_xtensa.py, ported: an ESP32-S3 artifact runs from flash, so
//! its text may carry no relocation.
//!
//! `--xip` artifacts are never patched: a call into libgcc left in the
//! text is a relocation, and the board refuses the whole program at load -
//! "AOT module load failed: cannot apply relocation to text section"
//! (spec/aot-xtensa.md §2). Which libgcc calls a program needs depends on
//! what it does - a REAL division, a number printed as text, LREAL math -
//! so the intrinsic set in the build's AOT_TARGETS["esp32s3"] is checked
//! against every example program, compiled for real by each compiler and
//! wamrc, and held at zero. It was four names until the bench found a
//! STRING program (musl's printf) and `demo_switch` (one double
//! conversion) each refused (2026-10-04).
//!
//! Needs a wamrc built with the Xtensa backend, and readelf; skips without
//! them, as the Python did.

mod support;

use std::path::{Path, PathBuf};
use std::process::Command;

use support::{for_each_compiler, run_build, said, toolchain_dir, wamrc_command};
use wasmplc_toolchain::build::{aot_target, wamrc_bin, which};

/// Examples that build from the .st alone. The others need a second input
/// (an io_map, a globals file, a Python task) and say nothing more here.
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

/// wamrc with an Xtensa backend, or why not (the `xtensa_wamrc` fixture).
fn xtensa_wamrc() -> Result<String, String> {
    let wamrc = wamrc_bin().ok_or("needs wamrc and readelf")?;
    if which("readelf").is_none() {
        return Err("needs wamrc and readelf".into());
    }
    let probe_dir = tempfile::tempdir().unwrap();
    let probe = probe_dir.path().join("p.wasm");
    std::fs::write(&probe, b"\0asm\x01\0\0\0").unwrap();
    let r = wamrc_command(&wamrc)
        .arg("--target=xtensa")
        .arg("--format=object")
        .arg("-o")
        .arg(probe_dir.path().join("p.o"))
        .arg(&probe)
        .output()
        .expect("wamrc runs");
    if !r.status.success() {
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&r.stdout),
            String::from_utf8_lossy(&r.stderr)
        );
        let text = text.trim();
        let tail: String = text
            .chars()
            .rev()
            .take(200)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        return Err(format!("this wamrc has no Xtensa backend: {tail}"));
    }
    Ok(wamrc)
}

/// The symbols `.rela.text` names - what the text would need patched.
fn text_relocations(obj: &Path) -> Vec<String> {
    let out = Command::new("readelf")
        .arg("-rW")
        .arg(obj)
        .output()
        .expect("readelf runs");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let mut names: Vec<String> = Vec::new();
    let mut inside = false;
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        if line.starts_with("Relocation section") {
            inside = line.contains("'.rela.text'");
            continue;
        }
        let parts: Vec<&str> = line.split_whitespace().collect();
        if inside && parts.len() >= 5 && parts[2].starts_with("R_XTENSA") {
            names.push(parts[4].to_owned());
        }
    }
    names.sort();
    names.dedup();
    names
}

#[test]
fn test_example_has_no_text_relocations_for_the_s3() {
    let wamrc = match xtensa_wamrc() {
        Ok(wamrc) => wamrc,
        Err(why) => {
            eprintln!("skipped: {why}");
            return;
        }
    };
    let esp32s3_args = aot_target("esp32s3").expect("the esp32s3 target").args;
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
            let obj = tmp.path().join(format!("{example}.o"));
            let compiled = wamrc_command(&wamrc)
                .args(esp32s3_args)
                .arg("--format=object")
                .arg("-o")
                .arg(&obj)
                .arg(&wasm)
                .output()
                .expect("wamrc runs");
            assert!(
                compiled.status.success(),
                "[{example}] {}",
                String::from_utf8_lossy(&compiled.stderr)
            );
            let left = text_relocations(&obj);
            assert!(
                left.is_empty(),
                "{example} calls libgcc from its text ({}), so the board would refuse it - \
                 name the operation in AOT_TARGETS['esp32s3']'s --enable-builtin-intrinsics",
                left.join(", ")
            );
        });
    }
}

/// `value` as wasm writes an integer: signed LEB128.
fn leb(mut value: i64) -> Vec<u8> {
    let mut out = Vec::new();
    loop {
        let byte = (value & 0x7f) as u8;
        value >>= 7;
        let last = (value == 0 && byte & 0x40 == 0) || (value == -1 && byte & 0x40 != 0);
        out.push(if last { byte } else { byte | 0x80 });
        if last {
            return out;
        }
    }
}

/// A length as wasm writes it: unsigned LEB128, then what it counts.
fn counted(content: &[u8]) -> Vec<u8> {
    let (mut out, mut left) = (Vec::new(), content.len());
    while left >= 0x80 {
        out.push(left as u8 | 0x80);
        left >>= 7;
    }
    out.push(left as u8);
    out.extend_from_slice(content);
    out
}

/// A module whose one function stores each constant at an address of its own.
fn module_that_stores(constants: &[u32]) -> Vec<u8> {
    let mut body = vec![0u8]; // no locals
    for (i, constant) in constants.iter().enumerate() {
        body.push(0x41); // i32.const, the address
        body.extend(leb(i as i64 * 4));
        body.push(0x41); // i32.const, the constant
        body.extend(leb(i64::from(*constant as i32)));
        body.extend([0x36, 2, 0]); // i32.store
    }
    body.push(0x0b);
    let mut code = vec![1u8];
    code.extend(counted(&body));
    let mut module = b"\0asm\x01\0\0\0".to_vec();
    for (id, content) in [
        (1u8, vec![1, 0x60, 0, 0]),  // a type: nothing in, nothing out
        (3, vec![1, 0]),             // a function of it
        (5, vec![1, 0, 1]),          // a memory of one page
        (7, vec![1, 1, b'f', 0, 0]), // the function, exported as "f"
        (10, code),
    ] {
        module.push(id);
        module.extend(counted(&content));
    }
    module
}

/// Every constant that function `f` of the object loads with `l32r`,
/// following the code as the CPU does: over the literals, to the return.
fn constants_loaded(obj: &Path, f: &str) -> Vec<u32> {
    let readelf = |option: &str| {
        let out = Command::new("readelf").arg(option).arg(obj).output();
        String::from_utf8_lossy(&out.expect("readelf runs").stdout).into_owned()
    };
    let hex = |s: &str| usize::from_str_radix(s, 16).unwrap();
    let sections = readelf("-SW");
    let text_line = sections.lines().find(|l| l.contains(" .text ")).unwrap();
    let after: Vec<&str> = text_line
        .split(" .text ")
        .nth(1)
        .unwrap()
        .split_whitespace()
        .collect();
    let (offset, size) = (hex(after[2]), hex(after[3]));
    let file = std::fs::read(obj).unwrap();
    let text = &file[offset..offset + size];
    let symbols = readelf("-sW");
    let symbol = symbols
        .lines()
        .find(|l| l.split_whitespace().last() == Some(f))
        .unwrap();
    let mut at = hex(symbol.split_whitespace().nth(1).unwrap());

    let mut loaded = Vec::new();
    loop {
        let short = usize::from(text[at]) | usize::from(text[at + 1]) << 8;
        if short == 0xf01d {
            return loaded; // retw.n, two bytes and maybe the last of the text
        }
        let long = short | usize::from(text[at + 2]) << 16;
        if long == 0x90 {
            return loaded; // retw
        }
        if long & 0x3f == 0x06 {
            // j: 18 bits of distance, signed
            let distance = ((long >> 6) as i32) << 14 >> 14;
            at = (at as i32 + 4 + distance) as usize;
            continue;
        }
        if long & 0xf == 0x1 {
            // l32r: words back from the next multiple of 4
            let back = (0x10000 - (long >> 8)) * 4;
            let literal = ((at + 3) & !3) - back;
            loaded.push(u32::from_le_bytes(
                text[literal..literal + 4].try_into().unwrap(),
            ));
        }
        at += if (0x8..=0xd).contains(&(long & 0xf)) {
            2
        } else {
            3
        };
    }
}

/// LLVM 22's assembler, as released, loads some constants from the place
/// next to theirs once a program passes 16 KB, and says nothing: on the
/// N16R8 a Python program stopped with "out of bounds memory access"
/// (2026-12-23). WasmPLC's LLVM has the fix; this is what notices a wamrc
/// built without it, whose files load and run - wrongly.
#[test]
fn test_every_constant_of_a_large_program_is_the_one_loaded_on_the_s3() {
    let wamrc = match xtensa_wamrc() {
        Ok(wamrc) => wamrc,
        Err(why) => {
            eprintln!("skipped: {why}");
            return;
        }
    };
    // Each needs a literal (no immediate holds it) and is there once, so a
    // load of its neighbour leaves one missing and another there twice.
    let constants: Vec<u32> = (0..3000).map(|i| 0x4000_0001 + i * 0x0001_0003).collect();
    let tmp = tempfile::tempdir().unwrap();
    let (wasm, obj) = (tmp.path().join("p.wasm"), tmp.path().join("p.o"));
    std::fs::write(&wasm, module_that_stores(&constants)).unwrap();
    let compiled = wamrc_command(&wamrc)
        .args(aot_target("esp32s3").expect("the esp32s3 target").args)
        .arg("--format=object")
        .arg("-o")
        .arg(&obj)
        .arg(&wasm)
        .output()
        .expect("wamrc runs");
    assert!(compiled.status.success(), "{}", said(&compiled));
    let mut loaded = constants_loaded(&obj, "aot_func_internal#0");
    loaded.retain(|value| constants.contains(value));
    loaded.sort_unstable();
    let wrong = constants
        .iter()
        .filter(|c| loaded.iter().filter(|l| l == c).count() != 1)
        .count();
    assert_eq!(
        wrong,
        0,
        "{wrong} of {} constants are not loaded once each: this wamrc's LLVM lacks \
         WasmPLC's fix (wasmplc-toolchain/wasmplc-build/WAMRC.md)",
        constants.len()
    );
}
