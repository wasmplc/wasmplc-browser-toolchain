//! What a division by 0 does, in each language (docs/usage.md "When a
//! program divides by zero", spec/standard-functions.md §2b) -
//! test_division_by_zero.py in Rust.
//!
//! Every answer the guide gives is run here on the real toolchain, with
//! each compiler there is, by a real scan engine - so the guide cannot
//! drift from what a program does. The answer is IEC 61131-3 Ed.3's: a
//! division by zero is an error, and a FAULT stops the task, wherever it is
//! written; MOD by 0 is 0 (Table 29). Where matiec answers otherwise the
//! test says so, and expects it to (`departs`). Where the answer is
//! surprising, the test says so.

#[path = "support/plctest_harness.rs"]
mod plctest_harness;
mod support;

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};

use plctest_harness::{build, build_options, generator_or_skip};
use serde_json::{json, Value};
use support::{for_each_compiler, installed_compiler, mpy_environment, scan_engine_binary};
use wasmplc_toolchain::plctest::{PlcProgram, PlcValue};

/// In every compiler's fault text: iecf's "division by zero in MAIN, line
/// 7", WebAssembly's trap "integer divide by zero" under matiec.
const BY_ZERO: &str = "by zero";
const MATIEC_DIV: &str = "its DIV function and block give the type's zero, ENO FALSE";
const MATIEC_REAL: &str = "a REAL divided by 0 is an infinity, 0.0 / 0.0 a NaN";

/// A project of one task, running each named POU.
fn project(directory: &Path, files: &[(&str, String)], instances: &[&str]) -> PathBuf {
    std::fs::create_dir_all(directory).unwrap();
    for (name, text) in files {
        std::fs::write(directory.join(name), text).unwrap();
    }
    let instances: Vec<Value> = instances
        .iter()
        .map(|pou| json!({"name": format!("{}_inst", pou.to_lowercase()), "pou": pou, "task": "task0"}))
        .collect();
    let config = json!({
        "schema": "wasmplc.project/v0",
        "platform": null,
        "config": {
            "name": "Config0", "resource": "Res0",
            "tasks": [{"name": "task0", "interval_us": 10000, "priority": 0}],
            "instances": instances,
        },
    });
    std::fs::write(directory.join("wasmplc.json"), config.to_string()).unwrap();
    directory.to_path_buf()
}

/// One scan from a cold start, with these inputs.
fn run(plc: &mut PlcProgram, inputs: &[(&str, PlcValue)]) -> Result<(), String> {
    plc.reset().map_err(|e| e.to_string())?;
    for (name, value) in inputs {
        plc.set(name, value.clone()).unwrap();
    }
    plc.tick(1).map_err(|e| {
        assert!(e.is_fault(), "a scan fails only by a fault: {e}");
        e.to_string()
    })
}

/// [`run`], which must fault by zero.
fn faults_by_zero(plc: &mut PlcProgram, inputs: &[(&str, PlcValue)]) {
    let fault = run(plc, inputs).expect_err("the scan should fault");
    assert!(fault.contains(BY_ZERO), "{fault}");
}

fn ok(plc: &mut PlcProgram, inputs: &[(&str, PlcValue)]) {
    run(plc, inputs).unwrap_or_else(|fault| panic!("faulted: {fault}"));
}

fn int(n: i64) -> PlcValue {
    PlcValue::from(n)
}

fn real(x: f64) -> PlcValue {
    PlcValue::from(x)
}

// -- ST: the operators, and the same arithmetic called as functions ---------

const ST: &str = "PROGRAM ByZero
VAR
    pick : INT;
    i_a : INT; i_b : INT; i_q : INT;
    d_a : DINT; d_b : DINT; d_q : DINT;
    l_a : LINT; l_b : LINT; l_q : LINT;
    u_a : UDINT; u_b : UDINT; u_q : UDINT;
    s_a : SINT; s_b : SINT; s_q : SINT;
    w_a : UINT; w_b : UINT; w_q : UINT;
    x_a : ULINT; x_b : ULINT; x_q : ULINT;
    r_a : REAL; r_b : REAL; r_q : REAL;
    ok : BOOL;
    t_a : TIME := T#1s;
    t_q : TIME;
    r_dint : DINT; r_int : INT; r_lint : LINT;
    r_text : STRING;
END_VAR
CASE pick OF
    1: i_q := i_a / i_b;
    2: i_q := i_a MOD i_b;
    3: d_q := d_a / d_b;
    4: d_q := d_a MOD d_b;
    5: l_q := l_a / l_b;
    6: l_q := l_a MOD l_b;
    7: u_q := u_a / u_b;
    8: u_q := u_a MOD u_b;
    9: r_q := r_a / r_b;
    10: i_q := DIV(i_a, i_b);
    11: i_q := MOD(i_a, i_b);
    12: r_q := DIV(r_a, r_b);
    13: i_q := DIV(EN := TRUE, IN1 := i_a, IN2 := i_b, ENO => ok);
    14: t_q := t_a / d_b;
    15: r_q := r_a * r_b; r_dint := REAL_TO_DINT(r_q); r_int := REAL_TO_INT(r_q);
        r_lint := REAL_TO_LINT(r_q);
    16: s_q := s_a / s_b;
    17: s_q := s_a MOD s_b;
    18: w_q := w_a / w_b;
    19: w_q := w_a MOD w_b;
    20: x_q := x_a / x_b;
    21: x_q := x_a MOD x_b;
    22: r_q := (r_a * r_b) * 0.0;
    23: r_q := (r_a * r_b) * 0.0; ok := r_q = r_q;
    24: r_q := r_a * r_b; r_text := REAL_TO_STRING(r_q);
    25: r_q := (r_a * r_b) * 0.0; r_text := REAL_TO_STRING(r_q);
END_CASE;
END_PROGRAM
";

/// The ST project, built once per compiler for the whole test binary (the
/// project folder is the binary's, so plctest's build cache serves every
/// test the same artifact - the Python's module-scoped fixture).
fn st_project() -> &'static Path {
    static FOLDER: std::sync::OnceLock<tempfile::TempDir> = std::sync::OnceLock::new();
    let folder = FOLDER.get_or_init(|| {
        let folder = tempfile::tempdir().unwrap();
        project(folder.path(), &[("ByZero.st", ST.to_owned())], &["ByZero"]);
        folder
    });
    folder.path()
}

/// Runs `body` on the ST program, once per compiler, with `departs`.
fn with_st(departs: &[(&str, &str)], body: impl Fn(&mut PlcProgram)) {
    scan_engine_binary();
    for_each_compiler(departs, |compiler| {
        let mut st = build(st_project(), compiler);
        body(&mut st);
    });
}

const WHOLE_NUMBER_DIVISIONS: [(&str, i64, &str, &str); 7] = [
    ("INT", 1, "i_a", "i_b"),
    ("DINT", 3, "d_a", "d_b"),
    ("LINT", 5, "l_a", "l_b"),
    ("UDINT", 7, "u_a", "u_b"),
    ("SINT", 16, "s_a", "s_b"),
    ("UINT", 18, "w_a", "w_b"),
    ("ULINT", 20, "x_a", "x_b"),
];

#[test]
fn test_a_whole_number_divided_by_0_faults_the_program() {
    with_st(&[], |st| {
        for (case, pick, a, b) in WHOLE_NUMBER_DIVISIONS {
            let fault = run(st, &[("pick", int(pick)), (a, int(7)), (b, int(0))])
                .expect_err(&format!("[{case}] the scan should fault"));
            assert!(fault.contains(BY_ZERO), "[{case}] {fault}");
            assert_eq!(st.state().unwrap(), "FAULT", "[{case}]");
        }
    });
}

const WHOLE_NUMBER_MODULOS: [(&str, i64, &str, &str, &str); 7] = [
    ("INT", 2, "i_a", "i_b", "i_q"),
    ("DINT", 4, "d_a", "d_b", "d_q"),
    ("LINT", 6, "l_a", "l_b", "l_q"),
    ("UDINT", 8, "u_a", "u_b", "u_q"),
    ("SINT", 17, "s_a", "s_b", "s_q"),
    ("UINT", 19, "w_a", "w_b", "w_q"),
    ("ULINT", 21, "x_a", "x_b", "x_q"),
];

/// Ed.3 Table 29 e: `x MOD 0` is 0.
#[test]
fn test_mod_0_is_0_and_the_scan_goes_on() {
    with_st(&[], |st| {
        for (case, pick, a, b, q) in WHOLE_NUMBER_MODULOS {
            run(st, &[("pick", int(pick)), (a, int(7)), (b, int(0))])
                .unwrap_or_else(|fault| panic!("[{case}] faulted: {fault}"));
            assert_eq!(st.get(q).unwrap(), 0, "[{case}]");
            assert_ne!(st.state().unwrap(), "FAULT", "[{case}]");
        }
    });
}

/// DIV(a, b) - what an FBD or LD DIV block is - is the operator called by
/// name: by 0, ENO not connected, it is the same error.
#[test]
fn test_div_called_as_a_function_by_0_faults_as_the_operator_does() {
    with_st(&[("matiec", MATIEC_DIV)], |st| {
        faults_by_zero(st, &[("pick", int(10)), ("i_a", int(7)), ("i_b", int(0))]);
        faults_by_zero(
            st,
            &[("pick", int(12)), ("r_a", real(1.0)), ("r_b", real(0.0))],
        );
    });
}

/// With ENO connected the program handles the error itself: DIV by 0 gives
/// 0 and ENO FALSE, and the task goes on - PLCnext's and the Siemens
/// S7-1200/1500 F-CPU's way (decided 2026-12-16).
#[test]
fn test_div_by_0_with_eno_connected_gives_0_and_eno_false() {
    with_st(&[], |st| {
        ok(st, &[("pick", int(13)), ("i_a", int(7)), ("i_b", int(2))]);
        assert!(st.get("i_q").unwrap() == 3 && st.get("ok").unwrap() == true);
        ok(st, &[("pick", int(13)), ("i_a", int(7)), ("i_b", int(0))]);
        assert!(st.get("i_q").unwrap() == 0 && st.get("ok").unwrap() == false);
        assert_ne!(st.state().unwrap(), "FAULT");
    });
}

#[test]
fn test_mod_called_as_a_function_by_0_is_0_and_en_eno_work() {
    with_st(&[], |st| {
        ok(st, &[("pick", int(11)), ("i_a", int(7)), ("i_b", int(0))]);
        assert_eq!(st.get("i_q").unwrap(), 0);
        ok(st, &[("pick", int(13)), ("i_a", int(7)), ("i_b", int(2))]);
        assert!(st.get("i_q").unwrap() == 3 && st.get("ok").unwrap() == true);
    });
}

#[test]
fn test_a_real_divided_by_0_faults() {
    with_st(&[("matiec", MATIEC_REAL)], |st| {
        for a in [1.0, -1.0, 0.0] {
            faults_by_zero(
                st,
                &[("pick", int(9)), ("r_a", real(a)), ("r_b", real(0.0))],
            );
        }
    });
}

/// A REAL past its range is IEEE 754's infinity, and the task goes on: not
/// a division, so not a fault.
#[test]
fn test_an_infinite_real_carries_on() {
    with_st(&[], |st| {
        ok(
            st,
            &[("pick", int(15)), ("r_a", real(1e38)), ("r_b", real(1e38))],
        );
        assert_eq!(st.get("r_q").unwrap(), f64::INFINITY);
        ok(
            st,
            &[("pick", int(15)), ("r_a", real(-1e38)), ("r_b", real(1e38))],
        );
        assert_eq!(st.get("r_q").unwrap(), f64::NEG_INFINITY);
        ok(
            st,
            &[("pick", int(22)), ("r_a", real(1e38)), ("r_b", real(1e38))],
        );
        assert!(
            matches!(st.get("r_q").unwrap(), PlcValue::Real(x) if x.is_nan()),
            "infinity times 0 is NaN"
        );
        ok(
            st,
            &[("pick", int(23)), ("r_a", real(1e38)), ("r_b", real(1e38))],
        );
        assert_eq!(
            st.get("ok").unwrap(),
            false,
            "a NaN is not equal even to itself"
        );
        assert_ne!(st.state().unwrap(), "FAULT");
    });
}

/// The C library's printf, under REAL_TO_STRING (spec §1) - where the
/// Workbench shows OPC UA's Infinity and NaN (spec/API.md §1).
#[test]
fn test_real_to_string_writes_them_the_c_library_s_way() {
    with_st(&[], |st| {
        ok(
            st,
            &[("pick", int(24)), ("r_a", real(1e38)), ("r_b", real(1e38))],
        );
        assert_eq!(st.get("r_text").unwrap(), "inf");
        ok(
            st,
            &[("pick", int(24)), ("r_a", real(-1e38)), ("r_b", real(1e38))],
        );
        assert_eq!(st.get("r_text").unwrap(), "-inf");
        ok(
            st,
            &[("pick", int(25)), ("r_a", real(1e38)), ("r_b", real(1e38))],
        );
        let text = st.get("r_text").unwrap();
        assert!(
            text == "nan" || text == "-nan",
            "a NaN's sign is the C library's to write: {text:?}"
        );
    });
}

/// There is no whole number for it: an error of the conversion, and the
/// variable keeps what it held - here its initial 0.
#[test]
fn test_an_infinity_made_a_whole_number_leaves_it_unchanged() {
    with_st(
        &[(
            "matiec",
            "it converts through LINT: +inf to a DINT or an INT is -1, to a LINT its largest",
        )],
        |st| {
            for a in [1e38, -1e38] {
                ok(
                    st,
                    &[("pick", int(15)), ("r_a", real(a)), ("r_b", real(1e38))],
                );
                let converted = [
                    st.get("r_dint").unwrap(),
                    st.get("r_int").unwrap(),
                    st.get("r_lint").unwrap(),
                ];
                assert!(converted.iter().all(|v| *v == 0), "{converted:?}");
            }
        },
    );
}

#[test]
fn test_a_time_divided_by_0_faults() {
    with_st(&[("matiec", "a TIME divided by 0 is T#-1s")], |st| {
        faults_by_zero(st, &[("pick", int(14)), ("d_b", int(0))]);
    });
}

/// The one division other than by 0 that has no answer in its type: an
/// overflow, which wraps, two's complement, as every integer overflow does
/// - and the task goes on. MOD -1 is 0, the smallest number too.
#[test]
fn test_the_smallest_number_divided_by_minus_1_wraps() {
    with_st(
        &[(
            "matiec",
            "a DINT or LINT faults with WebAssembly's integer overflow",
        )],
        |st| {
            let cases: [(i64, &str, i64, &str, &str, i64); 7] = [
                (1, "i_a", -32768, "i_b", "i_q", -32768),
                (16, "s_a", -128, "s_b", "s_q", -128),
                (2, "i_a", -32768, "i_b", "i_q", 0),
                (4, "d_a", -(1 << 31), "d_b", "d_q", 0),
                (6, "l_a", i64::MIN, "l_b", "l_q", 0),
                (3, "d_a", -(1 << 31), "d_b", "d_q", -(1 << 31)),
                (5, "l_a", i64::MIN, "l_b", "l_q", i64::MIN),
            ];
            for (pick, a, value, b, q, expected) in cases {
                ok(st, &[("pick", int(pick)), (a, int(value)), (b, int(-1))]);
                assert_eq!(st.get(q).unwrap(), expected, "pick {pick}");
            }
            assert_ne!(st.state().unwrap(), "FAULT");
        },
    );
}

#[test]
fn test_division_rounds_toward_0_and_mod_takes_the_sign_of_the_left() {
    with_st(&[], |st| {
        ok(st, &[("pick", int(1)), ("i_a", int(-7)), ("i_b", int(2))]);
        assert_eq!(st.get("i_q").unwrap(), -3);
        ok(st, &[("pick", int(2)), ("i_a", int(-7)), ("i_b", int(3))]);
        assert_eq!(st.get("i_q").unwrap(), -1);
        ok(st, &[("pick", int(2)), ("i_a", int(7)), ("i_b", int(-3))]);
        assert_eq!(st.get("i_q").unwrap(), 1);
    });
}

// -- IL: matiec's alone - iecf reads none (Ed.4 removed it) -------------------

const IL: &str = "FUNCTION il_div : INT
VAR_INPUT
    x : INT;
    y : INT;
END_VAR
    LD x
    DIV y
    ST il_div
END_FUNCTION

FUNCTION il_mod : INT
VAR_INPUT
    x : INT;
    y : INT;
END_VAR
    LD x
    MOD y
    ST il_mod
END_FUNCTION

PROGRAM IlByZero
VAR
    pick : INT;
    a : INT;
    b : INT;
    q : INT;
END_VAR
CASE pick OF
    1: q := il_div(a, b);
    2: q := il_mod(a, b);
END_CASE;
END_PROGRAM
";

/// The IL project built with matiec, or None, having said matiec is
/// missing (the Python's `matiec_paths` fixture).
fn il_program(test: &str, folder: &Path) -> Option<PlcProgram> {
    scan_engine_binary();
    let matiec = match installed_compiler("matiec") {
        Ok(matiec) => matiec,
        Err(why) => {
            eprintln!("{test}: skipped: {why}");
            return None;
        }
    };
    let project = project(folder, &[("IlByZero.st", IL.to_owned())], &["IlByZero"]);
    Some(build(&project, &matiec))
}

#[test]
fn test_matiec_il_div_by_0_faults() {
    let folder = tempfile::tempdir().unwrap();
    let Some(mut plc) = il_program("test_matiec_il_div_by_0_faults", folder.path()) else {
        return;
    };
    ok(&mut plc, &[("pick", int(1)), ("a", int(7)), ("b", int(2))]);
    assert_eq!(plc.get("q").unwrap(), 3);
    faults_by_zero(&mut plc, &[("pick", int(1)), ("a", int(7)), ("b", int(0))]);
}

/// matiec departs, strictly: IL's MOD has no test for 0, and faults.
#[test]
fn test_matiec_il_mod_by_0_is_0() {
    let folder = tempfile::tempdir().unwrap();
    let Some(mut plc) = il_program("test_matiec_il_mod_by_0_is_0", folder.path()) else {
        return;
    };
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        ok(&mut plc, &[("pick", int(2)), ("a", int(7)), ("b", int(2))]);
        assert_eq!(plc.get("q").unwrap(), 1);
        ok(&mut plc, &[("pick", int(2)), ("a", int(7)), ("b", int(0))]);
        assert_eq!(plc.get("q").unwrap(), 0);
    }));
    assert!(
        outcome.is_err(),
        "matiec was expected to depart (IL's MOD has no test for 0, and faults) and now passes"
    );
}

// -- FBD and LD: every block is a call, so DIV is the function ---------------

fn node_in(id: &str, expression: &str, y: i64) -> Value {
    json!({"id": id, "kind": "in", "expression": expression, "x": 0, "y": y})
}

fn node_block(id: &str, kind: &str, a: &str, b: &str, y: i64) -> Value {
    json!({"id": id, "kind": "block", "type": kind, "instance": null, "x": 2, "y": y,
           "inputs": [{"pin": "IN1", "source": {"node": a}}, {"pin": "IN2", "source": {"node": b}}]})
}

fn node_out(id: &str, expression: &str, source: &str, y: i64) -> Value {
    json!({"id": id, "kind": "out", "expression": expression, "x": 4, "y": y,
           "source": {"node": source}})
}

fn fbd() -> Value {
    json!({
        "kind": "fbd", "version": 0, "pou": "Ratio", "pouType": "program",
        "declarations": "VAR\n    a : INT;\n    b : INT;\n    q : INT;\n    m : INT;\n    ra : REAL;\n    rb : REAL;\n    rq : REAL;\nEND_VAR",
        "nodes": [
            node_in("a1", "a", 0), node_in("b1", "b", 1), node_block("div", "DIV", "a1", "b1", 0),
            node_out("q", "q", "div", 0),
            node_in("a2", "a", 3), node_in("b2", "b", 4), node_block("mod", "MOD", "a2", "b2", 3),
            node_out("m", "m", "mod", 3),
            node_in("ra", "ra", 6), node_in("rb", "rb", 7), node_block("rdiv", "DIV", "ra", "rb", 6),
            node_out("rq", "rq", "rdiv", 6),
        ],
    })
}

#[test]
fn test_fbd_div_block_by_0_faults() {
    scan_engine_binary();
    // The Python skipped before `departs` marked it: asked first here, so a
    // skip is not taken for a departure.
    if !generator_or_skip("test_fbd_div_block_by_0_faults") {
        return;
    }
    for_each_compiler(&[("matiec", MATIEC_DIV)], |compiler| {
        let folder = tempfile::tempdir().unwrap();
        let project = project(
            folder.path(),
            &[("Ratio.fbd", fbd().to_string())],
            &["Ratio"],
        );
        let mut plc = build(&project, compiler);
        ok(
            &mut plc,
            &[
                ("a", int(7)),
                ("b", int(2)),
                ("ra", real(1.0)),
                ("rb", real(4.0)),
            ],
        );
        assert!(
            plc.get("q").unwrap() == 3
                && plc.get("m").unwrap() == 1
                && plc.get("rq").unwrap() == 0.25
        );
        for inputs in [
            [
                ("a", int(7)),
                ("b", int(0)),
                ("ra", real(1.0)),
                ("rb", real(4.0)),
            ],
            [
                ("a", int(7)),
                ("b", int(1)),
                ("ra", real(1.0)),
                ("rb", real(0.0)),
            ],
        ] {
            faults_by_zero(&mut plc, &inputs);
        }
    });
}

// -- Blockly: "÷" is the operator, "remainder" is MOD ------------------------

fn get(name: &str) -> Value {
    json!({"block": {"type": "plc_get", "fields": {"NAME": name}}})
}

fn blocks() -> Value {
    json!({
        "kind": "lblk", "version": 0, "pou": "Share", "pouType": "program",
        "declarations": "VAR\n    a : INT;\n    b : INT;\n    q : INT;\n    m : INT;\nEND_VAR",
        "workspace": {"blocks": {"languageVersion": 0, "blocks": [
            {"type": "plc_set", "fields": {"NAME": "m"}, "inputs": {"VALUE": {"block": {
                "type": "math_modulo", "inputs": {"DIVIDEND": get("a"), "DIVISOR": get("b")}}}},
             "next": {"block": {"type": "plc_set", "fields": {"NAME": "q"}, "inputs": {"VALUE": {
                 "block": {"type": "math_arithmetic", "fields": {"OP": "DIVIDE"},
                           "inputs": {"A": get("a"), "B": get("b")}}}}}}},
        ]}},
    })
}

/// Its "remainder" by 0 is 0 - loop_blocks runs that.
#[test]
fn test_blockly_divide_by_0_faults() {
    scan_engine_binary();
    for_each_compiler(&[], |compiler| {
        if !generator_or_skip("test_blockly_divide_by_0_faults") {
            return;
        }
        let folder = tempfile::tempdir().unwrap();
        let project = project(
            folder.path(),
            &[("Share.lblk", blocks().to_string())],
            &["Share"],
        );
        let mut plc = build(&project, compiler);
        ok(&mut plc, &[("a", int(7)), ("b", int(2))]);
        assert!(plc.get("m").unwrap() == 1 && plc.get("q").unwrap() == 3);
        faults_by_zero(&mut plc, &[("a", int(7)), ("b", int(0))]);
    });
}

// -- Python: every division by 0 raises, and the task faults ----------------

#[test]
fn test_python_raises_on_every_division_by_0() {
    scan_engine_binary();
    for_each_compiler(&[], |compiler| {
        let mpy = match mpy_environment() {
            Ok(mpy) => mpy,
            Err(why) => {
                eprintln!("test_python_raises_on_every_division_by_0: skipped: {why}");
                return;
            }
        };
        for expression in ["7 % 0", "7 // 0", "7 / 0", "7.0 / 0.0"] {
            let folder = tempfile::tempdir().unwrap();
            std::fs::write(
                folder.path().join("calc.py"),
                format!("def scan():\n    q = {expression}\n"),
            )
            .unwrap();
            let config = json!({
                "schema": "wasmplc.project/v0", "platform": null,
                "config": {
                    "name": "Config0", "resource": "Res0",
                    "tasks": [{"name": "py", "interval_us": 10000, "priority": 0}],
                    "instances": [{"name": "calc_inst", "pou": "calc", "task": "py"}],
                },
            });
            std::fs::write(folder.path().join("wasmplc.json"), config.to_string()).unwrap();
            let mut options = build_options(compiler);
            options.environment.extend(mpy.iter().cloned());
            let mut plc = PlcProgram::build(folder.path(), &options)
                .unwrap_or_else(|why| panic!("[{}] [{expression}] {why}", compiler.name));
            let fault = plc.tick(1).expect_err("the task should fault");
            assert!(fault.is_fault(), "[{expression}] {fault}");
            let python: Vec<String> = plc
                .log(0)
                .unwrap()
                .iter()
                .filter(|e| e.get("source").and_then(Value::as_str) == Some("program"))
                .map(|e| e["text"].as_str().unwrap_or("").to_owned())
                .collect();
            assert!(
                python
                    .iter()
                    .any(|line| line.contains("ZeroDivisionError: divide by zero")),
                "[{expression}] {python:?}"
            );
            assert!(
                python
                    .iter()
                    .any(|line| line.contains("File \"calc.py\", line 2, in scan")),
                "[{expression}] {python:?}"
            );
        }
    });
}
