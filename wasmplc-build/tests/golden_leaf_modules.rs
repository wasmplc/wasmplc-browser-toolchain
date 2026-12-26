//! The leaf modules (task_config, loop_check, wasmplc_capabilities,
//! matiec_hints, matiec_fb_interface, graphical, eds_import) against what
//! their Python wrote on a real corpus, while the port is checked:
//!
//!     WASMPLC_GOLDEN_DIR=<dir> cargo test -p wasmplc-toolchain \
//!         --test golden_leaf_modules -- --ignored
//!
//! `<dir>/<module>/cases.json` is a list of cases, each its inputs and
//! `python`: `{"returns": <json.dumps of the result, or the text>}` or
//! `{"raises": "<Type>: <message>"}`. Ignored by default because the
//! golden files are made by the Python, outside the repository; asked
//! for, a missing directory fails.

use std::path::PathBuf;

use serde_json::{Map, Value};
use wasmplc_modkit::python_text::dumps;

fn golden_cases(module: &str) -> Vec<Map<String, Value>> {
    let directory = std::env::var("WASMPLC_GOLDEN_DIR")
        .expect("set WASMPLC_GOLDEN_DIR to the directory of the Python's golden cases");
    let path = PathBuf::from(directory).join(module).join("cases.json");
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path:?}: {e}"));
    let cases: Value = serde_json::from_str(&text).expect("golden cases are JSON");
    cases
        .as_array()
        .expect("a list of cases")
        .iter()
        .map(|case| case.as_object().expect("a case").clone())
        .collect()
}

/// What the Python said: Ok(text it returned) or Err(message it raised,
/// without the exception's type).
fn python_said(case: &Map<String, Value>) -> Result<String, String> {
    let python = &case["python"];
    if let Some(raised) = python.get("raises") {
        let raised = raised.as_str().expect("a message");
        let message = raised
            .split_once(": ")
            .map_or(raised, |(_, message)| message);
        return Err(message.to_owned());
    }
    Ok(python["returns"]
        .as_str()
        .expect("the returned text")
        .to_owned())
}

/// Runs every case through `answer` and counts; panics listing every case
/// that differs.
fn compare(module: &str, answer: impl Fn(&Map<String, Value>) -> Result<String, String>) {
    let cases = golden_cases(module);
    let mut differing = Vec::new();
    for case in &cases {
        let expected = python_said(case);
        let got = answer(case);
        if got != expected {
            differing.push(format!(
                "{} {}:\n  python: {expected:?}\n  rust:   {got:?}",
                case.get("kind").and_then(Value::as_str).unwrap_or(""),
                case.get("name").and_then(Value::as_str).unwrap_or("")
            ));
        }
    }
    println!(
        "{module}: {} of {} cases match",
        cases.len() - differing.len(),
        cases.len()
    );
    assert!(differing.is_empty(), "{}", differing.join("\n"));
}

fn object<'a>(case: &'a Map<String, Value>, key: &str) -> &'a Map<String, Value> {
    case[key].as_object().expect("an object")
}

#[test]
#[ignore = "reads the Python's golden cases: set WASMPLC_GOLDEN_DIR"]
fn wasmplc_capabilities_matches_the_python() {
    use wasmplc_toolchain::wasmplc_capabilities as caps;
    compare("wasmplc_capabilities", |case| {
        let kind = case["kind"].as_str().expect("a kind");
        let result = match kind {
            "expand_pins" => Value::Object(caps::expand_pins(object(case, "descriptor"))),
            "controller_capabilities" => {
                Value::Object(caps::controller_capabilities(object(case, "descriptor")))
            }
            "check_descriptor" => {
                let needs = caps::project_needs(case.get("io_map"));
                caps::summary(&caps::check(
                    &caps::controller_capabilities(object(case, "descriptor")),
                    None,
                    Some(&needs),
                ))
            }
            "project_needs" => Value::Object(caps::project_needs(case.get("io_map"))),
            "from_console_line" => caps::from_console_line(case["line"].as_str().expect("a line"))
                .map_err(|error| error.to_string())?,
            other => panic!("unknown kind {other}"),
        };
        Ok(dumps(&result))
    });
}

#[test]
#[ignore = "reads the Python's golden cases: set WASMPLC_GOLDEN_DIR"]
fn task_config_matches_the_python() {
    use wasmplc_toolchain::task_config::generate_configuration;
    compare("task_config", |case| {
        generate_configuration(object(case, "config")).map_err(|error| error.to_string())
    });
}

/// Where the Python raised and the port knowingly answers: a WHILE spelt
/// with a Turkish I is a loop to `re.IGNORECASE`, but its kind was the
/// matched text lowered (`whi̇le`, `whıle`), which `message()` then did
/// not know - a KeyError that ended the build. The port names it a WHILE.
const LOOP_CHECK_PYTHON_BUGS: [&str; 2] = ["st edge 10", "st edge 11"];

#[test]
#[ignore = "reads the Python's golden cases: set WASMPLC_GOLDEN_DIR"]
fn loop_check_matches_the_python() {
    use std::collections::BTreeMap;
    use wasmplc_toolchain::loop_check::{check_files, format_report, LoopFinding};

    fn finding(finding: &LoopFinding) -> Value {
        serde_json::json!({"file": finding.file, "line": finding.line, "kind": finding.kind.as_str(),
                           "excerpt": finding.excerpt, "message": finding.message()})
    }
    compare("loop_check", |case| {
        let files: BTreeMap<String, String> = object(case, "files")
            .iter()
            .map(|(name, text)| (name.clone(), text.as_str().expect("text").to_owned()))
            .collect();
        let (refused, warned) = check_files(&files);
        let name = case["name"].as_str().unwrap_or("");
        if LOOP_CHECK_PYTHON_BUGS.contains(&name) {
            assert!(refused.iter().all(|f| f.kind.as_str() == "while"), "{name}");
            return python_said(case);
        }
        let result = serde_json::json!({
            "refused": refused.iter().map(finding).collect::<Vec<_>>(),
            "warned": warned.iter().map(finding).collect::<Vec<_>>(),
            "report_refused": format_report(&refused, true),
            "report_warned": format_report(&warned, false),
        });
        Ok(wasmplc_modkit::python_text::dumps_with(
            &result,
            wasmplc_modkit::python_text::Dumps {
                ensure_ascii: false,
                ..Default::default()
            },
        ))
    });
}

#[test]
#[ignore = "reads the Python's golden cases: set WASMPLC_GOLDEN_DIR"]
fn matiec_hints_matches_the_python() {
    use wasmplc_toolchain::matiec_hints::hints;
    compare("matiec_hints", |case| {
        let said = hints(
            case["diagnostics"].as_str().expect("text"),
            case["source_text"].as_str().expect("text"),
        );
        Ok(dumps(&serde_json::json!(said)))
    });
}

#[test]
#[ignore = "reads the Python's golden cases: set WASMPLC_GOLDEN_DIR"]
fn matiec_fb_interface_matches_the_python() {
    use wasmplc_toolchain::matiec_fb_interface::parse_fb_interfaces;
    compare("matiec_fb_interface", |case| {
        let sources: Vec<&str> = case["sources"]
            .as_array()
            .expect("sources")
            .iter()
            .map(|source| source.as_str().expect("text"))
            .collect();
        let mut result = Map::new();
        for (fb_type, interface) in &parse_fb_interfaces(&sources).0 {
            result.insert(
                fb_type.clone(),
                serde_json::json!({"inputs": interface.inputs, "outputs": interface.outputs}),
            );
        }
        Ok(wasmplc_modkit::python_text::dumps_with(
            &Value::Object(result),
            wasmplc_modkit::python_text::Dumps {
                ensure_ascii: false,
                ..Default::default()
            },
        ))
    });
}

#[test]
#[ignore = "reads the Python's golden cases: set WASMPLC_GOLDEN_DIR"]
fn eds_import_matches_the_python() {
    use wasmplc_toolchain::eds_import::{extract, to_descriptor};
    compare("eds_import", |case| {
        let text = case["text"].as_str().expect("text");
        let result = match case["kind"].as_str().expect("a kind") {
            "extract" => {
                let info = extract(text).map_err(|error| error.to_string())?;
                let pdos: Vec<Value> = info
                    .pdos
                    .iter()
                    .map(|pdo| {
                        serde_json::json!({"name": pdo.name, "index": pdo.index as i64,
                            "subindex": pdo.subindex as i64, "length_bits": pdo.length_bits as i64,
                            "direction": pdo.direction})
                    })
                    .collect();
                serde_json::json!({
                    "id": info.id, "manufacturer": info.manufacturer, "board": info.board,
                    "description": info.description, "vendor_id": info.vendor_id as i64,
                    "product_code": info.product_code as i64, "revision": info.revision as i64,
                    "pdos": pdos, "dropped_padding": info.dropped_padding,
                })
            }
            "to_descriptor" => {
                let (id, yaml) = to_descriptor(text, case["override"].as_str())
                    .map_err(|error| error.to_string())?;
                serde_json::json!([id, yaml])
            }
            other => panic!("unknown kind {other}"),
        };
        Ok(wasmplc_modkit::python_text::dumps_with(
            &result,
            wasmplc_modkit::python_text::Dumps {
                ensure_ascii: false,
                ..Default::default()
            },
        ))
    });
}

#[test]
#[ignore = "reads the Python's golden cases: set WASMPLC_GOLDEN_DIR"]
fn graphical_matches_the_python() {
    use std::path::Path;
    use wasmplc_toolchain::graphical::{generate_project, is_graphical};
    compare("graphical", |case| {
        let result = match case["kind"].as_str().expect("a kind") {
            "generate_project" => {
                let files =
                    generate_project(Path::new(case["project_dir"].as_str().expect("a path")))
                        .map_err(|error| error.to_string())?;
                serde_json::json!(files)
            }
            "is_graphical" => Value::Bool(is_graphical(Path::new(
                case["path"].as_str().expect("a path"),
            ))),
            other => panic!("unknown kind {other}"),
        };
        Ok(wasmplc_modkit::python_text::dumps_with(
            &result,
            wasmplc_modkit::python_text::Dumps {
                ensure_ascii: false,
                ..Default::default()
            },
        ))
    });
}
