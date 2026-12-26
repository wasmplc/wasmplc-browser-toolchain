//! wasmplc_capabilities against what the Python answers: the vectors in
//! server/tests/capability-vectors.json (written from the Python by
//! server/tests/make_capability_vectors.py), the same file the server's
//! copy of these rules is held to.
//!
//! A vector is what went in and what came out of the Python - or, where
//! the Python raised (a shape it could not read) or knowingly answers
//! otherwise, the answer the vector gives for Rust with its reason.

use std::path::PathBuf;

use serde_json::{json, Map, Value};
use wasmplc_toolchain::wasmplc_capabilities::{
    analog_of_io, aot_target_for, check, check_analog, check_pwm, check_rgb,
    controller_capabilities, expand_pins, gpio_lines_of_io, linear_memory_bytes, memory_warning,
    program_memory_needs, project_needs, pwm_of_io, python_str, rgb_of_io, summary, Finding,
};

struct Vector {
    name: String,
    args: Map<String, Value>,
    expected: Value,
}

/// The engineering server's checkout, whose files these tests read as they
/// are (its catalog, its capability vectors): `WASMPLC_SERVER_DIR`, or
/// `wasmplc-server` beside this repository, as a workspace has it. The
/// toolchain was a folder of that repository until 2026-12-26.
fn server_dir() -> PathBuf {
    std::env::var_os("WASMPLC_SERVER_DIR")
        .filter(|named| !named.is_empty())
        .map_or_else(
            || PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../wasmplc-server"),
            PathBuf::from,
        )
}

fn vectors_file() -> PathBuf {
    server_dir().join("server/tests/capability-vectors.json")
}

fn vectors_of(function: &str) -> Vec<Vector> {
    let text = std::fs::read_to_string(vectors_file()).expect("the capability vectors are there");
    let all: Value = serde_json::from_str(&text).expect("the vectors are JSON");
    let vectors = all[function]
        .as_array()
        .unwrap_or_else(|| panic!("no vectors for {function}"));
    vectors
        .iter()
        .map(|vector| {
            let name = vector["name"].as_str().expect("a name").to_owned();
            let python = &vector["python"];
            let expected = match vector.get("rust_instead") {
                Some(instead) => {
                    assert!(vector["why"].is_string(), "{name}: no reason given");
                    instead.clone()
                }
                None => {
                    assert!(python.get("raises").is_none(), "{name}: Python raised");
                    python["returns"].clone()
                }
            };
            Vector {
                name,
                args: vector["args"].as_object().expect("args").clone(),
                expected,
            }
        })
        .collect()
}

fn bytes_of(hex: &Value) -> Vec<u8> {
    let hex = hex.as_str().expect("hex");
    (0..hex.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).expect("hex"))
        .collect()
}

fn object_of<'a>(vector: &'a Vector, key: &str) -> Option<&'a Map<String, Value>> {
    vector.args.get(key).and_then(Value::as_object)
}

/// Every vector of `function`, answered by `answer`, is what the vector
/// expects - in the order of its keys too, which `==` on JSON does not
/// look at; and there are `at_least` of them, so a file that lost its
/// vectors is not a test that passes.
fn agree(function: &str, at_least: usize, answer: impl Fn(&Vector) -> Value) -> usize {
    let vectors = vectors_of(function);
    assert!(vectors.len() >= at_least, "{function}: too few vectors");
    for vector in &vectors {
        let got = answer(vector);
        assert_eq!(got, vector.expected, "{function}: {}", vector.name);
        assert_eq!(
            got.to_string(),
            vector.expected.to_string(),
            "{function}: {} (key order)",
            vector.name
        );
    }
    vectors.len()
}

#[test]
fn check_finds_what_python_finds_in_its_words() {
    agree("check", 120, |vector| {
        let target = object_of(vector, "target").expect("a target");
        summary(&check(
            target,
            object_of(vector, "producer"),
            object_of(vector, "needs"),
        ))
    });
}

#[test]
fn a_project_is_checked_against_a_descriptor_as_the_build_checks_it() {
    agree("check_of_descriptor", 10, |vector| {
        let descriptor = object_of(vector, "descriptor").expect("a descriptor");
        let needs = project_needs(vector.args.get("io_map"));
        summary(&check(
            &controller_capabilities(descriptor),
            None,
            Some(&needs),
        ))
    });
}

#[test]
fn the_three_checks_of_lines_answer_alone_as_in_python() {
    let given = |vector: &Vector, key: &str| vector.args.get(key).cloned();
    agree("check_pwm", 5, |vector| {
        summary(&check_pwm(
            given(vector, "cap").as_ref(),
            given(vector, "wanted").as_ref(),
        ))
    });
    agree("check_analog", 5, |vector| {
        summary(&check_analog(
            given(vector, "cap").as_ref(),
            given(vector, "wanted").as_ref(),
        ))
    });
    agree("check_rgb", 5, |vector| {
        summary(&check_rgb(
            given(vector, "cap").as_ref(),
            given(vector, "wanted").as_ref(),
        ))
    });
}

#[test]
fn a_summary_is_the_json_python_sends() {
    agree("summary", 4, |vector| {
        let findings: Vec<Finding> = vector.args["findings"]
            .as_array()
            .expect("findings")
            .iter()
            .map(|finding| Finding {
                code: python_str(&finding["code"]),
                message: python_str(&finding["message"]),
                blocking: finding["blocking"] == json!(true),
            })
            .collect();
        summary(&findings)
    });
}

#[test]
fn a_project_needs_what_python_says_it_needs() {
    agree("project_needs", 60, |vector| {
        Value::Object(project_needs(vector.args.get("io_map")))
    });
}

#[test]
fn a_descriptor_answers_what_python_says_it_answers() {
    agree("controller_capabilities", 40, |vector| {
        let descriptor = object_of(vector, "descriptor").expect("a descriptor");
        Value::Object(controller_capabilities(descriptor))
    });
    agree("expand_pins", 30, |vector| {
        let descriptor = object_of(vector, "descriptor").expect("a descriptor");
        Value::Object(expand_pins(descriptor))
    });
}

#[test]
fn the_target_of_an_arch_is_pythons() {
    agree("aot_target_for", 8, |vector| {
        json!(aot_target_for(
            object_of(vector, "artifact").expect("an artifact"),
            object_of(vector, "archs").expect("archs"),
        ))
    });
}

#[test]
fn the_lines_of_a_module_are_pythons() {
    let entries = |vector: &Vector| vector.args.get("entries").cloned().unwrap_or(Value::Null);
    agree("gpio_lines_of_io", 15, |vector| {
        json!(gpio_lines_of_io(&entries(vector)))
    });
    agree("pwm_of_io", 15, |vector| json!(pwm_of_io(&entries(vector))));
    agree("analog_of_io", 15, |vector| {
        json!(analog_of_io(&entries(vector)))
    });
    agree("rgb_of_io", 15, |vector| json!(rgb_of_io(&entries(vector))));
}

#[test]
fn the_memory_of_a_program_is_pythons() {
    agree("linear_memory_bytes", 30, |vector| {
        json!(linear_memory_bytes(&bytes_of(&vector.args["wasm"])))
    });
    agree("program_memory_needs", 10, |vector| {
        json!(program_memory_needs(
            &bytes_of(&vector.args["wasm"]),
            vector.args["interpreted"] == json!(true),
        ))
    });
    agree("memory_warning", 20, |vector| {
        let warning = memory_warning(
            &bytes_of(&vector.args["wasm"]),
            vector.args["interpreted"] == json!(true),
            vector.args.get("limit"),
        );
        json!(warning.map(|warning| warning.as_dict()))
    });
}
