//! Building a diagram without a browser (spec/graphical-languages.md §12;
//! test_headless_generate.py).
//!
//! The load-bearing test here is `test_the_committed_bundle_is_not_stale`.
//! Everything else in this file checks that the headless path WORKS; that
//! one checks it is still the same code the Workbench runs. Without it the
//! whole design collapses back into the two-implementations problem it
//! exists to avoid - the bundle would just be a slowly-drifting copy of the
//! generator.
//!
//! The Python skipped every test when node or the bundle was missing; a
//! missing tool is a failure here, saying what to install.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::Command;

use serde_json::Value;
use wasmplc_toolchain::graphical::{
    build_generator, generate_project, generator_available, generator_path, is_graphical,
    node_executable, toolchain_dir, workbench_dir, GeneratorError,
};
use wasmplc_toolchain::task_config::generate_configuration;

fn demo_project() -> PathBuf {
    toolchain_dir().join("examples").join("demo_ld_project")
}

fn demo_ld_st() -> String {
    std::fs::read_to_string(toolchain_dir().join("examples").join("demo_ld.st"))
        .expect("demo_ld.st")
}

/// The node the generator runs on - a failure saying what to install when
/// there is none, or no bundle.
fn node() -> PathBuf {
    let (usable, reason) = generator_available();
    assert!(usable, "{reason} - install Node.js (https://nodejs.org)");
    node_executable().expect("node")
}

fn files_of(project: &std::path::Path) -> BTreeMap<String, String> {
    node();
    generate_project(project)
        .expect("the project generates")
        .into_iter()
        .collect()
}

#[test]
fn test_generates_st_from_a_ladder_document() {
    let files = files_of(&demo_project());
    assert!(
        files.contains_key("latch.ld.st"),
        "the .ld should be replaced by generated ST"
    );
    assert!(
        !files.contains_key("latch.ld"),
        "and the document itself must not reach matiec"
    );
    assert!(files["latch.ld.st"].contains("motor := AND(OR(start, motor), NOT(halt));"));
}

/// demo_ld_project/latch.ld and demo_ld.st are the same ladder by two
/// routes: the diagram, and the hand-checked ST the pipeline tests
/// compile. If they ever disagree, one of them is lying about what the
/// ladder means.
#[test]
fn test_the_generated_pou_matches_the_committed_example() {
    let files = files_of(&demo_project());
    assert!(demo_ld_st().contains(files["latch.ld.st"].as_str()));
}

/// The other half of the same claim: the CONFIGURATION demo_ld.st carries
/// by hand is what this project's wasmplc.json generates.
#[test]
fn test_the_generated_configuration_matches_the_committed_example() {
    let files = files_of(&demo_project());
    let project: Value = serde_json::from_str(&files["wasmplc.json"]).expect("JSON");
    let config = project["config"].as_object().expect("a config");
    let configuration = generate_configuration(config).expect("a configuration");
    assert!(demo_ld_st().contains(configuration.as_str()));
}

/// It must not appear twice in the payload, and must never be fed to
/// matiec as a source file - fileKind() defaults unknown names to 'st', so
/// passing it through would do exactly that.
#[test]
fn test_wasmplc_json_is_config_not_source() {
    node();
    let payload = generate_project(&demo_project()).expect("the project generates");
    let names: Vec<&str> = payload.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(
        names.iter().filter(|name| **name == "wasmplc.json").count(),
        1
    );
    let files: BTreeMap<String, String> = payload.into_iter().collect();
    let project: Value = serde_json::from_str(&files["wasmplc.json"]).expect("JSON");
    assert!(project["schema"]
        .as_str()
        .is_some_and(|schema| !schema.is_empty()));
}

/// Exit code 2 means "your diagram is wrong"; 1 means "your command is
/// wrong". A CI script needs to tell those apart.
#[test]
fn test_an_invalid_document_is_reported_as_a_document_error() {
    let node = node();
    let project = tempfile::tempdir().expect("a temp dir");
    std::fs::write(
        project.path().join("broken.ld"),
        r#"{"kind": "ld", "version": 0, "pou": "X", "nodes": ["#,
    )
    .expect("written");
    let GeneratorError(message) = generate_project(project.path()).expect_err("refused");
    assert!(
        message.contains("JSON") || message.contains("json"),
        "{message}"
    );

    let done = Command::new(node)
        .arg(generator_path())
        .arg(project.path())
        .output()
        .expect("node runs");
    assert_eq!(done.status.code(), Some(2));
}

#[test]
fn test_a_missing_directory_is_a_usage_error() {
    let node = node();
    let project = tempfile::tempdir().expect("a temp dir");
    let done = Command::new(node)
        .arg(generator_path())
        .arg(project.path().join("nope"))
        .output()
        .expect("node runs");
    assert_eq!(done.status.code(), Some(1));
}

/// The wrapper refuses a missing directory itself, before node runs.
#[test]
fn test_generate_project_refuses_what_is_no_directory() {
    node();
    let project = tempfile::tempdir().expect("a temp dir");
    let missing = project.path().join("nope");
    assert_eq!(
        generate_project(&missing),
        Err(GeneratorError(format!(
            "{} is not a directory",
            missing.display()
        )))
    );
}

#[test]
fn test_a_project_without_diagrams_passes_through_untouched() {
    let project = tempfile::tempdir().expect("a temp dir");
    let main = "PROGRAM P\nVAR\nEND_VAR\nEND_PROGRAM\n";
    std::fs::write(project.path().join("main.st"), main).expect("written");
    let files = files_of(project.path());
    assert_eq!(
        files,
        BTreeMap::from([("main.st".to_owned(), main.to_owned())])
    );
}

/// The build payload feeds a freshness comparison in the Workbench and a
/// build cache here; readdir order must not leak into it.
#[test]
fn test_output_is_deterministic() {
    node();
    assert_eq!(
        generate_project(&demo_project()),
        generate_project(&demo_project())
    );
}

#[test]
fn test_is_graphical() {
    for (path, graphical) in [
        ("a.ld", true),
        ("dir/A.LD", true),
        ("x.sfc", true),
        ("x.fbd", true),
        ("x.Lblk", true),
        ("x.ld.st", false),
        ("x.st", false),
        (".ld", false),
        ("ld", false),
        ("x.ld.", false),
        ("", false),
    ] {
        assert_eq!(
            is_graphical(std::path::Path::new(path)),
            graphical,
            "{path}"
        );
    }
}

/// wasmplc-toolchain/wasmplc-build/graphical/generate.mjs must be what the current TypeScript
/// compiles to. This is the ONLY thing standing between "one generator,
/// invoked headlessly" and "two generators that agree for now" - see
/// spec/graphical-languages.md §12.
///
/// Fix a failure by rebuilding and committing:
///     cd workbench && pnpm run build:generator
#[test]
fn test_the_committed_bundle_is_not_stale() {
    node();
    assert!(
        workbench_dir().join("node_modules").is_dir(),
        "workbench/node_modules missing - run `pnpm install` in workbench/"
    );
    let out_dir = tempfile::tempdir().expect("a temp dir");
    let fresh = build_generator(Some(out_dir.path())).expect("the bundle builds");
    assert!(
        std::fs::read_to_string(fresh).expect("the fresh bundle")
            == std::fs::read_to_string(generator_path()).expect("the committed bundle"),
        "wasmplc-toolchain/wasmplc-build/graphical/generate.mjs is stale - the generator TypeScript \
         changed without rebuilding the bundle. Run `pnpm run build:generator` \
         in workbench/ and commit the result."
    );
}
