//! Compares gen_layout and wasm_sections with golden cases the Python
//! modules wrote (they are gone since 2026-12-17; golden files recorded
//! from them before still check the port):
//!
//!     cargo run --example golden_check -- GOLDEN_DIR
//!
//! GOLDEN_DIR holds `gen_layout/*.jsonl` and `wasm_sections/*.jsonl`, one
//! case a line: a call, its arguments, and what the Python gave (a result,
//! an error's message, files written). Prints each mismatch, then the
//! counts; exits 1 on any mismatch.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use wasmplc_modkit::gen_layout::{self, Field};
use wasmplc_modkit::python_text::dumps;
use wasmplc_modkit::wasm_sections;

fn fields(v: &Value) -> Vec<Field> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|f| f.as_object().unwrap().clone())
        .collect()
}

fn layout_result(r: Result<(Vec<Field>, u64), gen_layout::SpecError>) -> Result<Value, String> {
    r.map(|(laid_out, size)| {
        Value::Array(vec![
            Value::Array(laid_out.into_iter().map(Value::Object).collect()),
            Value::from(size),
        ])
    })
    .map_err(|e| e.to_string())
}

/// One gen_layout case: None when it matches, else what differs.
fn check_gen_layout(case: &Map<String, Value>) -> Option<String> {
    let args = case["args"].as_array().unwrap();
    let expected: Result<Value, String> = match case.get("error") {
        Some(e) => Err(e.as_str().unwrap().to_owned()),
        None => Ok(case["result"].clone()),
    };
    let got: Result<Value, String> = match case["fn"].as_str().unwrap() {
        "layout_fields" => layout_result(gen_layout::layout_fields(&fields(&args[0]))),
        "build_retain_layout" => layout_result(gen_layout::build_retain_layout(&fields(&args[0]))),
        "c_field" => Ok(Value::from(gen_layout::c_field(
            args[0].as_object().unwrap(),
        ))),
        "offset_asserts" => Ok(Value::from(gen_layout::offset_asserts(
            args[0].as_str().unwrap(),
            &fields(&args[1]),
        ))),
        "write_function" => {
            let entries: Vec<(u64, String, String)> = args[3]
                .as_array()
                .unwrap()
                .iter()
                .map(|t| {
                    (
                        t[0].as_u64().unwrap(),
                        t[1].as_str().unwrap().to_owned(),
                        t[2].as_str().unwrap().to_owned(),
                    )
                })
                .collect();
            // The Python's store closure, as the statements it gave.
            let table: Vec<[String; 4]> = case["store"]
                .as_array()
                .map(|rows| {
                    rows.iter()
                        .map(|r| std::array::from_fn(|i| r[i].as_str().unwrap().to_owned()))
                        .collect()
                })
                .unwrap_or_default();
            let store = |c: &str, a: &str, f: &str| {
                table
                    .iter()
                    .find(|row| row[0] == c && row[1] == a && row[2] == f)
                    .map(|row| row[3].clone())
                    .unwrap_or_else(|| format!("<no store recorded for {c}>"))
            };
            let store_ref: &dyn Fn(&str, &str, &str) -> String = &store;
            Ok(Value::from(gen_layout::write_function(
                args[0].as_str().unwrap(),
                args[1].as_str().unwrap(),
                args[2].as_str().unwrap(),
                &entries,
                case["store"].is_array().then_some(store_ref),
            )))
        }
        "generate" => {
            let dir = tempfile::tempdir().unwrap();
            let out = dir.path().join("sub").join("dir");
            match gen_layout::generate(&args[0], &out) {
                Ok(stats) => {
                    let mut seen = Map::new();
                    seen.insert("pi_size".into(), stats.pi_size.into());
                    seen.insert("retain_size".into(), stats.retain_size.into());
                    seen.insert("symbol_count".into(), stats.symbol_count.into());
                    for (name, text) in case["files"].as_object().unwrap() {
                        let written = std::fs::read_to_string(out.join(name)).unwrap();
                        if written != text.as_str().unwrap() {
                            return Some(format!("{name} differs:\n{written}\n---\n{text}"));
                        }
                    }
                    Ok(Value::Object(seen))
                }
                Err(e) => Err(e.to_string()),
            }
        }
        other => return Some(format!("unknown fn {other}")),
    };
    let same = match (&got, &expected) {
        (Ok(g), Ok(e)) => dumps(g) == dumps(e),
        (Err(g), Err(e)) => g == e,
        _ => false,
    };
    (!same).then(|| format!("got {got:?}\nexpected {expected:?}"))
}

fn hashed(bytes: Option<&[u8]>) -> Value {
    match bytes {
        None => Value::Null,
        Some(b) => {
            let mut m = Map::new();
            m.insert(
                "sha256".into(),
                Sha256::digest(b)
                    .iter()
                    .map(|x| format!("{x:02x}"))
                    .collect::<String>()
                    .into(),
            );
            m.insert("len".into(), b.len().into());
            Value::Object(m)
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

fn check_wasm_sections(case: &Map<String, Value>) -> Option<String> {
    let module = || match case.get("file") {
        Some(f) => std::fs::read(f.as_str().unwrap()).unwrap(),
        None => unhex(case["hex"].as_str().unwrap()),
    };
    let (got, expected) = match case["fn"].as_str().unwrap() {
        "leb128_u" => (
            Value::from(hex(&wasm_sections::leb128_u(case["n"].as_u64().unwrap()))),
            case["hex"].clone(),
        ),
        "custom_section" => (
            Value::from(hex(&wasm_sections::custom_section(
                case["name"].as_str().unwrap(),
                &unhex(case["payload"].as_str().unwrap()),
            ))),
            case["hex"].clone(),
        ),
        "read_custom_section" => {
            let m = module();
            let got = hashed(wasm_sections::read_custom_section(
                &m,
                case["name"].as_str().unwrap(),
            ));
            // Where the Python raised IndexError, the port says "not there".
            let expected = match &case["result"] {
                Value::String(s) if s == "IndexError" => Value::Null,
                other => other.clone(),
            };
            (got, expected)
        }
        "inject" => {
            let m = module();
            let debug_files: Option<Vec<String>> = case["debug_files"]
                .as_array()
                .map(|a| a.iter().map(|s| s.as_str().unwrap().to_owned()).collect());
            let out = wasm_sections::inject_identity_and_symbols(
                &m,
                &case["identity"],
                &case["symbols"],
                case.get("tasks").filter(|v| !v.is_null()),
                case.get("io").filter(|v| !v.is_null()),
                debug_files.as_deref(),
                case.get("debug_kind")
                    .and_then(Value::as_str)
                    .unwrap_or(wasm_sections::DEFAULT_DEBUG_KIND),
            );
            (hashed(Some(&out)), case["result"].clone())
        }
        other => return Some(format!("unknown fn {other}")),
    };
    (got != expected).then(|| format!("got {got}\nexpected {expected}"))
}

/// A module's checker: None when a case matches, else what differs.
type Check = fn(&Map<String, Value>) -> Option<String>;

fn jsonl(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "jsonl"))
        .collect();
    files.sort();
    files
}

fn main() -> ExitCode {
    let golden = PathBuf::from(
        std::env::args()
            .nth(1)
            .expect("usage: golden_check GOLDEN_DIR"),
    );
    let mut failed = 0;
    let checks: [(&str, Check); 2] = [
        ("gen_layout", check_gen_layout),
        ("wasm_sections", check_wasm_sections),
    ];
    for (module, check) in checks {
        for file in jsonl(&golden.join(module)) {
            let (mut matched, mut total) = (0, 0);
            for (n, line) in std::fs::read_to_string(&file).unwrap().lines().enumerate() {
                let case: Map<String, Value> = serde_json::from_str(line).unwrap();
                total += 1;
                match check(&case) {
                    None => matched += 1,
                    Some(why) => {
                        failed += 1;
                        println!("MISMATCH {}:{}: {why}", file.display(), n + 1);
                    }
                }
            }
            println!("{module} {}: {matched}/{total} matched", file.display());
        }
    }
    if failed == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
