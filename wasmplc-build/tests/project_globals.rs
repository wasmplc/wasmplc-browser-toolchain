//! test_project_globals.py's direct tests - globals.gvl, the project's
//! plain globals (spec/io-tags.md §7): read as declarations, refused with
//! the file's own line when matiec could not take them, spliced into the
//! CONFIGURATION, and reached from POUs through the injected VAR_EXTERNAL.
//!
//! test_the_spliced_globals_compile builds through `wasmplc-build`, once
//! per installed compiler.

mod support;

use regex::Regex;
use wasmplc_toolchain::project_globals::{
    check_names, parse_globals, remap_diagnostics, splice_globals, GLOBALS_FILE_NAME,
};
use wasmplc_toolchain::project_io::{
    io_globals, parse_io_map, splice_external_blocks, SpecError, EXTERNAL_MARKER,
};

const GVL: &str = "\
(* the plant's globals *)
VAR_GLOBAL
    counter : INT;
    a, b : REAL := 1.5;   (* two at once *)
    note : STRING := 'x;y';
END_VAR
VAR_GLOBAL CONSTANT
    MAX_N : INT := 10;
END_VAR
VAR_GLOBAL RETAIN total : DINT; END_VAR
";

const CONFIGURED: &str = "\
PROGRAM main
  counter := counter + MAX_N;
END_PROGRAM

CONFIGURATION Config0
    RESOURCE Res0 ON PLC
        TASK t(INTERVAL := T#10ms, PRIORITY := 0);
        PROGRAM p0 WITH t : main;
    END_RESOURCE
END_CONFIGURATION
";

fn assert_raises<T: std::fmt::Debug>(result: Result<T, SpecError>, pattern: &str) {
    let error = result.expect_err("a SpecError");
    let re = Regex::new(pattern).unwrap();
    assert!(
        re.is_match(error.message()),
        "{pattern:?} not in {:?}",
        error.message()
    );
}

fn gvl(text: &str) -> Vec<wasmplc_toolchain::project_io::Global> {
    parse_globals(text, GLOBALS_FILE_NAME).unwrap()
}

#[test]
fn test_reads_every_declaration_with_its_block_and_line() {
    let got: Vec<(String, String, bool, bool, usize)> = gvl(GVL)
        .into_iter()
        .map(|g| {
            (
                g.name,
                g.type_text,
                g.constant,
                g.retain.unwrap(),
                g.line.unwrap(),
            )
        })
        .collect();
    let want = [
        ("counter", "INT", false, false, 3),
        ("a", "REAL", false, false, 4),
        ("b", "REAL", false, false, 4),
        ("note", "STRING", false, false, 5),
        ("MAX_N", "INT", true, false, 8),
        ("total", "DINT", false, true, 10),
    ]
    .map(|(n, t, c, r, l)| (n.to_owned(), t.to_owned(), c, r, l));
    assert_eq!(got, want);
}

#[test]
fn test_an_empty_file_declares_nothing() {
    assert!(gvl("").is_empty());
    assert!(gvl("(* nothing yet *)\n").is_empty());
}

#[test]
fn test_refuses_what_the_build_could_not_compile_on_its_own_line() {
    let cases: [(&str, usize, &str); 9] = [
        ("x : INT;", 1, "only VAR_GLOBAL"),
        (
            "VAR_GLOBAL\n  a : INT;\nEND_VAR\nPROGRAM p END_PROGRAM\n",
            4,
            "only VAR_GLOBAL",
        ),
        (
            "VAR_GLOBAL\n  lamp AT %QX0.0 : BOOL;\nEND_VAR",
            2,
            "belongs in the I/O map",
        ),
        ("VAR_GLOBAL\n  2x : INT;\nEND_VAR", 2, "not a variable name"),
        ("VAR_GLOBAL\n  y;\nEND_VAR", 2, "not a declaration"),
        ("VAR_GLOBAL PERSISTENT a : INT; END_VAR", 1, "not supported"),
        (
            "VAR_GLOBAL CONSTANT RETAIN a : INT := 1; END_VAR",
            1,
            "both CONSTANT and RETAIN",
        ),
        (
            "VAR_GLOBAL\n\n  s : STRING[20];\nEND_VAR",
            3,
            "string with a length",
        ),
        (
            "VAR_GLOBAL\n  v : ARRAY[0..2] OF INT;\nEND_VAR",
            2,
            "needs a named type",
        ),
    ];
    for (text, line, message) in cases {
        assert_raises(
            parse_globals(text, GLOBALS_FILE_NAME),
            &format!(r"^globals\.gvl:{line}: .*{message}"),
        );
    }
}

#[test]
fn test_a_name_is_declared_once_across_the_file_and_the_io_map() {
    let io_map = parse_io_map(
        r#"{"version": 0, "buses": [{"name": "gpio0", "kind": "gpio", "params": {"chip": "/dev/gpiochip0"}}], "channels": [{"owner": "gpio0", "channel": "5", "direction": "input", "at": "%IX0.5", "label": "START_BUTTON"}]}"#,
    )
    .unwrap();
    assert_raises(
        check_names(
            &gvl("VAR_GLOBAL\n  start_button : BOOL;\nEND_VAR"),
            &io_globals(&io_map),
        ),
        r"globals\.gvl:2: 'start_button' is already an I/O tag",
    );
    assert_raises(
        check_names(&gvl("VAR_GLOBAL\n  a : INT;\n  A : INT;\nEND_VAR"), &[]),
        r"globals\.gvl:3: 'A' is already declared on line 2",
    );
}

#[test]
fn test_spliced_after_the_configuration_line_as_its_own_lines() {
    let (out, first, count) = splice_globals(CONFIGURED, GVL).unwrap();
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines[first - 2], "CONFIGURATION Config0");
    assert_eq!(
        lines[first - 1..first - 1 + count],
        GVL.lines().collect::<Vec<_>>()[..]
    );
    // Nothing the user wrote above the CONFIGURATION moved.
    assert_eq!(
        lines[..first - 1],
        CONFIGURED.lines().collect::<Vec<_>>()[..first - 1]
    );
}

#[test]
fn test_an_empty_block_is_left_out_without_moving_a_line() {
    let text = "VAR_GLOBAL\nEND_VAR\nVAR_GLOBAL CONSTANT\n    K : INT := 1;\nEND_VAR\n";
    let (out, first, count) = splice_globals(CONFIGURED, text).unwrap();
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(count, 5);
    assert!(lines[first - 1].trim().is_empty() && lines[first].trim().is_empty());
    assert_eq!(lines[first + 1], "VAR_GLOBAL CONSTANT");
}

#[test]
fn test_a_constant_is_external_constant_and_a_function_is_refused() {
    let out = splice_external_blocks(CONFIGURED, &gvl(GVL)).unwrap();
    let header = out.lines().next().unwrap();
    assert!(header.contains(&format!(
        "VAR_EXTERNAL {EXTERNAL_MARKER} counter : INT; END_VAR"
    )));
    assert!(header.contains(&format!(
        "VAR_EXTERNAL CONSTANT {EXTERNAL_MARKER} MAX_N : INT; END_VAR"
    )));
    assert_raises(
        splice_external_blocks(
            "FUNCTION f : INT\n  f := counter;\nEND_FUNCTION\n",
            &gvl(GVL),
        ),
        "globals.gvl: global variable 'counter' is referenced in FUNCTION 'f'",
    );
}

#[test]
fn test_a_member_or_an_initial_value_is_not_a_declaration() {
    // `motor.counter` is a member, not the global; `x : INT := MAX_N`
    // declares x and USES the global - so it is injected.
    let src = "PROGRAM p\nVAR x : INT := MAX_N; END_VAR\n  x := motor.counter;\nEND_PROGRAM\n";
    let out = splice_external_blocks(src, &gvl(GVL)).unwrap();
    let header = out.lines().next().unwrap();
    assert!(header.contains("MAX_N : INT;"));
    assert!(!header.contains("counter : INT;"));
}

#[test]
fn test_diagnostics_name_the_file_and_line_they_are_about() {
    let diag = "p.st:3: error: before\n\
                p.st:7: error: in the file\n\
                p.st:8-5..8-9: error: a span in it\n\
                p.st:20: error: after\n";
    assert_eq!(
        remap_diagnostics(diag, "p.st", 6, 10, GLOBALS_FILE_NAME),
        "p.st:3: error: before\n\
         globals.gvl:2: error: in the file\n\
         globals.gvl:3-5..3-9: error: a span in it\n\
         p.st:10: error: after\n"
    );
}

#[test]
fn test_the_spliced_globals_compile() {
    support::for_each_compiler(&[], |compiler| {
        let (spliced, _, _) = splice_globals(CONFIGURED, GVL).unwrap();
        let source =
            splice_external_blocks(&spliced, &parse_globals(GVL, GLOBALS_FILE_NAME).unwrap())
                .unwrap();
        let workdir = tempfile::tempdir().unwrap();
        let result = support::build(compiler, workdir.path(), &source, &[]);
        assert!(
            result.status.success(),
            "[{}] {}",
            compiler.name,
            support::said(&result)
        );
    });
}
