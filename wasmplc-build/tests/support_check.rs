//! The shared test helpers themselves (support/mod.rs): a program builds
//! on every installed compiler and says what it holds, and a departing
//! compiler is held to departing.
mod support;

use support::{for_each_compiler, schedule, symbols};

const PROGRAM: &str = "PROGRAM main\nVAR count : INT; END_VAR\ncount := count + 1;\nEND_PROGRAM\n\
CONFIGURATION config\nRESOURCE res ON PLC\nTASK fast(INTERVAL := T#10ms, PRIORITY := 1);\n\
PROGRAM inst WITH fast : main;\nEND_RESOURCE\nEND_CONFIGURATION\n";

#[test]
fn a_program_builds_on_every_compiler_and_names_its_symbols() {
    for_each_compiler(&[], |compiler| {
        let dir = tempfile::tempdir().unwrap();
        let found = symbols(compiler, dir.path(), PROGRAM, &[]);
        assert!(
            found
                .iter()
                .any(|s| s["path"].as_str().is_some_and(|p| p.ends_with("COUNT"))),
            "[{}] {found:?}",
            compiler.name
        );
        let module = std::fs::read(dir.path().join("project.wasm")).unwrap();
        let tasks = support::section_json(&module, "wasmplc.tasks");
        let tasks = schedule(tasks.as_array().unwrap());
        assert_eq!(tasks[0]["interval_us"], 10_000, "[{}]", compiler.name);
    });
}

#[test]
fn a_compiler_said_to_depart_must_fail() {
    let outcome = std::panic::catch_unwind(|| {
        for_each_compiler(&[("iecf", "only to test the helper")], |_| {});
    });
    if support::installed_compiler("iecf").is_ok() {
        assert!(
            outcome.is_err(),
            "a departing compiler that passes is a failure"
        );
    }
}
