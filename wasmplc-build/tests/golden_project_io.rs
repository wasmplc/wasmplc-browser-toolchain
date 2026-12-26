//! project_io and project_globals against what their Python returned on a
//! real corpus (every call made while build.py built the examples with
//! both compilers and while their Python tests ran, recorded, plus
//! hand-made edge cases), while the port is checked:
//!
//!     WASMPLC_GOLDEN_DIR=<dir> cargo test -p wasmplc-toolchain \
//!         --test golden_project_io -- --ignored --nocapture
//!
//! `<dir>/project_io/*.jsonl` holds one call a line: `fn`, `args`,
//! `kwargs`, and `returns` (json.dumps of the result) or `raises` (the
//! SpecError's message) or `crash` (Python died with another exception -
//! counted apart, since there is no Python answer to equal). Ignored by
//! default because the golden files are made by the Python, outside the
//! repository; asked for, a missing directory fails.

use std::path::PathBuf;

use serde_json::{Map, Value};
use wasmplc_modkit::gen_layout::Field;
use wasmplc_modkit::python_text::dumps;
use wasmplc_toolchain::project_globals::{
    check_names, parse_globals, remap_diagnostics, splice_globals, GLOBALS_FILE_NAME,
};
use wasmplc_toolchain::project_io::{
    generate_global_block, generate_io_manifest, generate_monitor_manifest, io_globals, mask_st,
    output_safe_state_warnings, parse_io_map, splice_external_blocks, splice_global_block, Global,
};

fn global_of(dict: &Value) -> Global {
    Global {
        name: dict["name"].as_str().unwrap().to_owned(),
        type_text: dict["type"].as_str().unwrap().to_owned(),
        constant: dict["constant"].as_bool().unwrap(),
        retain: dict.get("retain").and_then(Value::as_bool),
        line: dict.get("line").and_then(Value::as_u64).map(|l| l as usize),
        what: dict["what"].as_str().unwrap().to_owned(),
        file: dict["file"].as_str().unwrap().to_owned(),
    }
}

fn globals_of(list: &Value) -> Vec<Global> {
    list.as_array().unwrap().iter().map(global_of).collect()
}

fn dicts(globals: &[Global]) -> Value {
    Value::Array(globals.iter().map(Global::as_dict).collect())
}

fn fields(list: &Value) -> Vec<Field> {
    list.as_array()
        .unwrap()
        .iter()
        .map(|f| f.as_object().unwrap().clone())
        .collect()
}

fn text(v: &Value) -> &str {
    v.as_str().unwrap()
}

/// What Python's `_mask_st` wrote, made byte-aligned as mask_st is: each
/// character it blanked becomes as many spaces as the character has bytes.
fn python_mask_in_bytes(source: &str, python_mask: &str) -> String {
    source
        .chars()
        .zip(python_mask.chars())
        .map(|(original, masked)| {
            if original == masked {
                original.to_string()
            } else {
                " ".repeat(original.len_utf8())
            }
        })
        .collect()
}

/// The Rust answer to one recorded call: Ok(json.dumps of the result) or
/// Err(the message).
fn answer(case: &Map<String, Value>) -> Result<String, String> {
    let args = case["args"].as_array().unwrap();
    let kwargs = case["kwargs"].as_object().unwrap();
    let arg = |i: usize, name: &str| args.get(i).or_else(|| kwargs.get(name));
    let message = |e: wasmplc_toolchain::project_io::SpecError| e.to_string();
    let as_text = |s: String| dumps(&Value::from(s));
    match case["fn"].as_str().unwrap() {
        "parse_io_map" => parse_io_map(text(&args[0]))
            .map(|v| dumps(&v))
            .map_err(message),
        "generate_global_block" => Ok(as_text(generate_global_block(&args[0]))),
        "splice_global_block" => splice_global_block(text(&args[0]), &args[1])
            .map(as_text)
            .map_err(message),
        "io_globals" => Ok(dumps(&dicts(&io_globals(&args[0])))),
        "splice_external_blocks" => splice_external_blocks(text(&args[0]), &globals_of(&args[1]))
            .map(as_text)
            .map_err(message),
        "generate_monitor_manifest" => {
            Ok(dumps(&Value::Array(generate_monitor_manifest(&args[0]))))
        }
        "generate_io_manifest" => generate_io_manifest(&args[0], &fields(&args[1]))
            .map(|v| dumps(&Value::Array(v)))
            .map_err(message),
        "output_safe_state_warnings" => {
            Ok(dumps(&Value::from(output_safe_state_warnings(&args[0]))))
        }
        "_mask_st" => Ok(as_text(mask_st(text(&args[0])))),
        "parse_globals" => {
            let file_name = arg(1, "file_name").map_or(GLOBALS_FILE_NAME, text);
            parse_globals(text(&args[0]), file_name)
                .map(|g| dumps(&dicts(&g)))
                .map_err(message)
        }
        "check_names" => check_names(&globals_of(&args[0]), &globals_of(&args[1]))
            .map(|()| "null".to_owned())
            .map_err(message),
        "splice_globals" => splice_globals(text(&args[0]), text(&args[1]))
            .map(|(source, first, count)| {
                dumps(&Value::Array(vec![
                    Value::from(source),
                    Value::from(first),
                    Value::from(count),
                ]))
            })
            .map_err(message),
        "remap_diagnostics" => Ok(as_text(remap_diagnostics(
            text(&args[0]),
            text(&args[1]),
            args[2].as_u64().unwrap() as usize,
            args[3].as_u64().unwrap() as usize,
            arg(4, "globals_name").map_or(GLOBALS_FILE_NAME, text),
        ))),
        other => panic!("no Rust for {other}"),
    }
}

#[test]
#[ignore = "needs the Python's golden cases: WASMPLC_GOLDEN_DIR"]
fn golden_project_io_and_project_globals() {
    let directory = std::env::var("WASMPLC_GOLDEN_DIR")
        .expect("set WASMPLC_GOLDEN_DIR to the directory of the Python's golden cases");
    let directory = PathBuf::from(directory).join("project_io");
    let mut paths: Vec<PathBuf> = std::fs::read_dir(&directory)
        .unwrap_or_else(|e| panic!("{directory:?}: {e}"))
        .map(|entry| entry.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "jsonl"))
        .collect();
    paths.sort();
    let (mut matched, mut crashes) = (0, Vec::new());
    let mut differing = Vec::new();
    for path in &paths {
        for line in std::fs::read_to_string(path).unwrap().lines() {
            let case: Map<String, Value> = serde_json::from_str(line).unwrap();
            if let Some(crash) = case.get("crash") {
                crashes.push(format!(
                    "{} -> Python {}; Rust {:?}",
                    case["fn"],
                    crash,
                    answer(&case)
                ));
                continue;
            }
            let mut expected: Result<String, String> = match case.get("raises") {
                Some(raised) => Err(text(raised).to_owned()),
                None => Ok(text(&case["returns"]).to_owned()),
            };
            if case["fn"] == "_mask_st" {
                let python: String = serde_json::from_str(expected.as_ref().unwrap()).unwrap();
                expected = Ok(dumps(&Value::from(python_mask_in_bytes(
                    text(&case["args"][0]),
                    &python,
                ))));
            }
            let got = answer(&case);
            if got == expected {
                matched += 1;
            } else {
                differing.push(format!(
                    "{} {}\n  python: {expected:?}\n  rust:   {got:?}",
                    case["fn"],
                    dumps(&case["args"]).chars().take(300).collect::<String>()
                ));
            }
        }
    }
    println!(
        "project_io/project_globals: {matched} matched, {} differ, {} Python crashes",
        differing.len(),
        crashes.len()
    );
    for crash in &crashes {
        println!("python crash: {crash}");
    }
    assert!(
        differing.is_empty(),
        "{} differ:\n{}",
        differing.len(),
        differing.join("\n")
    );
}
