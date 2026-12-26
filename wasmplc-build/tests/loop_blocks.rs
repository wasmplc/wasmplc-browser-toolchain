//! A block program, built and run (spec/blockly.md §8 B0) -
//! test_loop_blocks.py in Rust.
//!
//! `examples/demo_lblk_project/Fill.lblk` is a workspace Blockly itself
//! saved (Blockly 13.4.0), wrapped in the `.lblk` envelope. Nothing here has
//! a browser in it: the blocks become ST through the Workbench's own
//! reader, bundled at wasmplc-toolchain/wasmplc-build/graphical/generate.mjs, then the compiler
//! compiles that ST and a real scan_engine runs it - the same road a chart
//! or a ladder takes.
//!
//! The workbench test "demo parity with wasmplc-toolchain/wasmplc-build/examples/
//! demo_lblk_project" pins the ST this compiles; this file says the program
//! it describes RUNS: the pump starts low and stops high, remembers which
//! between the two (a program keeps its variables from one scan to the
//! next), and the stacks run top to bottom, every scan.

#[path = "support/plctest_harness.rs"]
mod plctest_harness;
mod support;

use std::path::{Path, PathBuf};

use plctest_harness::{build, examples, generator_or_skip};
use serde_json::{json, Value};
use support::{for_each_compiler, scan_engine_binary, Compiler};
use wasmplc_toolchain::graphical::generate_project;
use wasmplc_toolchain::plctest::PlcProgram;

fn project() -> PathBuf {
    examples().join("demo_lblk_project")
}

fn bell() -> PathBuf {
    examples().join("demo_lblk_bell_project")
}

fn blink() -> PathBuf {
    examples().join("demo_lblk_blink_project")
}

/// Runs `body` on `document` built, once per compiler (skipping, saying
/// why, without the generator).
fn with_program(test: &str, document: PathBuf, body: impl Fn(&mut PlcProgram)) {
    scan_engine_binary();
    for_each_compiler(&[], |compiler| {
        if !generator_or_skip(test) {
            return;
        }
        let mut plc = build(&document, compiler);
        body(&mut plc);
    });
}

fn generated(project: &Path) -> Vec<(String, String)> {
    generate_project(project).unwrap_or_else(|why| panic!("{}: {why}", project.display()))
}

fn file<'a>(files: &'a [(String, String)], name: &str) -> &'a str {
    files
        .iter()
        .find(|(file, _)| file == name)
        .map(|(_, text)| text.as_str())
        .unwrap_or_else(|| panic!("no {name} generated"))
}

#[test]
fn test_the_blocks_reach_matiec_as_st_and_the_document_does_not() {
    if !generator_or_skip("test_the_blocks_reach_matiec_as_st_and_the_document_does_not") {
        return;
    }
    let files = generated(&project());
    assert!(
        !files.iter().any(|(name, _)| name == "Fill.lblk"),
        "the JSON must never be fed to matiec"
    );
    assert!(file(&files, "Fill.lblk.st").starts_with("PROGRAM Fill\n"));
    assert!(file(&files, "Fill.lblk.st").contains("full := level >= 80;"));
}

#[test]
fn test_the_pump_fills_between_two_levels() {
    with_program(
        "test_the_pump_fills_between_two_levels",
        project().join("Fill.lblk"),
        |plc| {
            plc.set("level", 50).unwrap();
            plc.tick(1).unwrap();
            assert_eq!(
                plc.get("pump").unwrap(),
                false,
                "half full at a cold start: nothing says to start"
            );

            plc.set("level", 10).unwrap();
            plc.tick(1).unwrap();
            assert_eq!(plc.get("pump").unwrap(), true, "low: the pump starts");

            plc.set("level", 50).unwrap();
            plc.tick(1).unwrap();
            assert_eq!(
                plc.get("pump").unwrap(),
                true,
                "between the two levels it keeps running - it remembers"
            );
            assert_eq!(plc.get("full").unwrap(), false);

            plc.set("level", 85).unwrap();
            plc.tick(1).unwrap();
            assert_eq!(plc.get("pump").unwrap(), false, "high: the pump stops");
            assert_eq!(plc.get("full").unwrap(), true);

            plc.set("level", 50).unwrap();
            plc.tick(1).unwrap();
            assert_eq!(
                plc.get("pump").unwrap(),
                false,
                "and stays stopped on the way down"
            );
            assert_eq!(plc.get("full").unwrap(), false);
        },
    );
}

/// The counting stack sits below the one that starts the pump, so it sees
/// the pump already on in the scan that started it.
#[test]
fn test_every_stack_runs_every_scan_in_order() {
    with_program(
        "test_every_stack_runs_every_scan_in_order",
        project().join("Fill.lblk"),
        |plc| {
            plc.set("level", 10).unwrap();
            plc.tick(1).unwrap();
            assert_eq!(
                plc.get("pumped").unwrap(),
                1,
                "the stack below saw the pump the stack above started"
            );
            plc.tick(4).unwrap();
            assert_eq!(plc.get("pumped").unwrap(), 5);

            plc.set("level", 90).unwrap();
            plc.tick(1).unwrap();
            plc.tick(3).unwrap();
            assert_eq!(
                plc.get("pumped").unwrap(),
                5,
                "a stopped pump is not counted"
            );
        },
    );
}

// -- B2: the PLC blocks (spec/blockly.md §8 B2) ------------------------------
//
// examples/demo_lblk_bell_project/Doorbell.lblk uses every kind of block B2
// added: an edge into a pulse timer, a counter, an on-delay timer inside an
// "if", "repeat N times", "turn on / off", and a number written beside a
// REAL. The workbench test "the doorbell example" pins the ST; these say it
// runs as the blocks read.

#[test]
fn test_a_press_rings_the_bell_for_one_second_once() {
    with_program(
        "test_a_press_rings_the_bell_for_one_second_once",
        bell().join("Doorbell.lblk"),
        |plc| {
            plc.tick(1).unwrap();
            assert_eq!(plc.get("bell").unwrap(), false);

            plc.set("button", true).unwrap();
            plc.tick(1).unwrap();
            assert_eq!(plc.get("bell").unwrap(), true, "the press starts the pulse");
            plc.advance(0.5).unwrap();
            assert_eq!(
                plc.get("bell").unwrap(),
                true,
                "half a second in, it still rings"
            );
            plc.advance(0.6).unwrap();
            assert_eq!(
                plc.get("bell").unwrap(),
                false,
                "after one second, it stops - though the button is still held"
            );

            plc.set("button", false).unwrap();
            plc.tick(1).unwrap();
            plc.set("button", true).unwrap();
            plc.tick(1).unwrap();
            assert_eq!(plc.get("bell").unwrap(), true, "a new press rings again");
        },
    );
}

#[test]
fn test_presses_are_counted_and_the_door_resets_the_count() {
    with_program(
        "test_presses_are_counted_and_the_door_resets_the_count",
        bell().join("Doorbell.lblk"),
        |plc| {
            for _ in 0..3 {
                plc.set("button", true).unwrap();
                plc.tick(1).unwrap();
                plc.set("button", false).unwrap();
                plc.tick(1).unwrap();
            }
            assert_eq!(plc.get("presses").unwrap(), 3);
            plc.set("door", true).unwrap();
            plc.tick(1).unwrap();
            assert_eq!(plc.get("presses").unwrap(), 0);
        },
    );
}

#[test]
fn test_the_alarm_goes_once_the_door_has_been_open_two_seconds() {
    with_program(
        "test_the_alarm_goes_once_the_door_has_been_open_two_seconds",
        bell().join("Doorbell.lblk"),
        |plc| {
            plc.set("door", true).unwrap();
            plc.tick(1).unwrap();
            assert_eq!(plc.get("alarm").unwrap(), false);
            plc.advance(1.5).unwrap();
            assert_eq!(plc.get("alarm").unwrap(), false, "open for 1.5 s - not yet");
            plc.advance(0.6).unwrap();
            assert_eq!(plc.get("alarm").unwrap(), true, "open for over 2 s");
            plc.set("door", false).unwrap();
            plc.tick(1).unwrap();
            assert_eq!(
                plc.get("alarm").unwrap(),
                false,
                "the else branch turns it off"
            );
        },
    );
}

#[test]
fn test_repeat_runs_inside_one_scan_and_a_real_takes_its_point() {
    with_program(
        "test_repeat_runs_inside_one_scan_and_a_real_takes_its_point",
        bell().join("Doorbell.lblk"),
        |plc| {
            plc.tick(3).unwrap();
            assert_eq!(
                plc.get("sum").unwrap(),
                10,
                "0, then five times +2, every scan - not growing from scan to scan"
            );
            assert_eq!(plc.get("speed").unwrap(), 3.0);
        },
    );
}

// -- B4: the guide's blinker, in blocks (docs/usage.md, spec §8 B4) ----------
//
// docs/usage.md writes one program - a lamp one second on, one second off -
// in every language, and every version is run before it is written down.
// examples/demo_lblk_blink_project/Blink.lblk is the blocks version. It is
// checked against the guide's own ST version, built from the same text the
// guide shows: the two must blink alike, sample for sample.

const GUIDE_ST: &str = "PROGRAM Blink
VAR
    lamp AT %QX0.0 : BOOL;
END_VAR
VAR
    onTime : TON;
    offTime : TON;
END_VAR

onTime(IN := NOT offTime.Q, PT := T#1s);
offTime(IN := onTime.Q, PT := T#1s);
lamp := NOT onTime.Q;

END_PROGRAM
";

/// The lamp, every 100 ms - the guide's own picture of a blinker.
fn strip(plc: &mut PlcProgram, samples: usize) -> String {
    let mut out = String::new();
    for _ in 0..samples {
        plc.advance(0.1).unwrap();
        out.push(if plc.get("lamp").unwrap() == true {
            '#'
        } else {
            '.'
        });
    }
    out
}

#[test]
fn test_the_blinker_in_blocks_blinks_like_the_guides_st() {
    scan_engine_binary();
    for_each_compiler(&[], |compiler| {
        if !generator_or_skip("test_the_blinker_in_blocks_blinks_like_the_guides_st") {
            return;
        }
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(folder.path().join("Blink.st"), GUIDE_ST).unwrap();
        std::fs::copy(
            blink().join("wasmplc.json"),
            folder.path().join("wasmplc.json"),
        )
        .unwrap();
        let mut blocks = build(&blink().join("Blink.lblk"), compiler);
        let mut st = build(folder.path(), compiler);
        let blocks_strip = strip(&mut blocks, 40);
        assert_eq!(
            blocks_strip,
            strip(&mut st, 40),
            "the blocks and the guide's ST must blink alike"
        );
        // The picture the guide prints, exactly.
        assert_eq!(blocks_strip, "#########.........#########.........####");
    });
}

// -- After the first release: "remainder" and "constrain" (spec §8) ---------
//
// The two Math blocks §4 promised, in a program written here. What the
// reader writes follows matiec's rules (MOD on whole numbers only, LIMIT on
// three of one type - the workbench tests pin the ST); this says what it
// writes runs as the blocks read. And a remainder of a division by 0 is 0:
// the scan goes on.

fn value(block: Value) -> Value {
    json!({ "block": block })
}

fn get(name: &str) -> Value {
    value(json!({"type": "plc_get", "fields": {"NAME": name}}))
}

fn number(n: i64) -> Value {
    value(json!({"type": "math_number", "fields": {"NUM": n}}))
}

fn set(name: &str, assigned: Value, then: Option<Value>) -> Value {
    let mut block =
        json!({"type": "plc_set", "fields": {"NAME": name}, "inputs": {"VALUE": assigned}});
    if let Some(then) = then {
        block["next"] = value(then);
    }
    block
}

fn math() -> Value {
    json!({
        "kind": "lblk",
        "version": 0,
        "pou": "Math",
        "pouType": "program",
        "declarations": "VAR\n    whole : INT;\n    divisor : INT;\n    rest : INT;\n    level : REAL;\n    kept : REAL;\nEND_VAR",
        "workspace": {"blocks": {"languageVersion": 0, "blocks": [
            set("rest", value(json!({"type": "math_modulo", "inputs": {
                "DIVIDEND": get("whole"), "DIVISOR": get("divisor")}})),
                Some(set("kept", value(json!({"type": "math_constrain", "inputs": {
                    "VALUE": get("level"), "LOW": number(0), "HIGH": number(100)}})), None))),
        ]}},
    })
}

fn read_config() -> Value {
    serde_json::from_str(&std::fs::read_to_string(project().join("wasmplc.json")).unwrap()).unwrap()
}

/// MATH in a project of its own: Fill's task, running it.
fn math_project(folder: &Path) -> PathBuf {
    let mut config = read_config();
    config["config"]["instances"][0]["pou"] = json!("Math");
    std::fs::write(folder.join("wasmplc.json"), config.to_string()).unwrap();
    std::fs::write(folder.join("Math.lblk"), math().to_string()).unwrap();
    folder.to_path_buf()
}

fn with_math(test: &str, body: impl Fn(&mut PlcProgram)) {
    scan_engine_binary();
    for_each_compiler(&[], |compiler: &Compiler| {
        if !generator_or_skip(test) {
            return;
        }
        let folder = tempfile::tempdir().unwrap();
        let mut plc = build(&math_project(folder.path()).join("Math.lblk"), compiler);
        body(&mut plc);
    });
}

#[test]
fn test_the_two_math_blocks_reach_matiec_as_mod_and_limit() {
    if !generator_or_skip("test_the_two_math_blocks_reach_matiec_as_mod_and_limit") {
        return;
    }
    let folder = tempfile::tempdir().unwrap();
    let files = generated(&math_project(folder.path()));
    let st = file(&files, "Math.lblk.st");
    assert!(st.contains("rest := whole MOD divisor;"), "{st}");
    assert!(st.contains("kept := LIMIT(0.0, level, 100.0);"), "{st}");
}

#[test]
fn test_remainder_is_what_is_left_and_of_0_is_0() {
    with_math("test_remainder_is_what_is_left_and_of_0_is_0", |plc| {
        plc.set("whole", 17).unwrap();
        plc.set("divisor", 5).unwrap();
        plc.tick(1).unwrap();
        assert_eq!(plc.get("rest").unwrap(), 2);
        plc.set("divisor", 0).unwrap();
        plc.set("level", 30.0).unwrap();
        plc.tick(1).unwrap();
        assert_eq!(
            plc.get("rest").unwrap(),
            0,
            "a division by 0 leaves 0 - matiec writes the test in"
        );
        assert_eq!(
            plc.get("kept").unwrap(),
            30.0,
            "and the scan went on to the next block"
        );
    });
}

#[test]
fn test_constrain_keeps_a_value_between_its_two_ends() {
    with_math("test_constrain_keeps_a_value_between_its_two_ends", |plc| {
        for (given, kept) in [(150.0, 100.0), (-3.5, 0.0), (42.5, 42.5), (100.0, 100.0)] {
            plc.set("level", given).unwrap();
            plc.tick(1).unwrap();
            assert_eq!(
                plc.get("kept").unwrap(),
                kept,
                "{given} kept between 0 and 100"
            );
        }
    });
}

// -- B5: a function block made in blocks (spec §8 B5) ------------------------
//
// Motor.lblk is a FUNCTION_BLOCK: `running` once `start` has been on for
// 2 s - an input, an output and a timer of its own. Plant.lblk places it
// twice, from Project blocks; Line.st places it by name, as any library.
// The workbench test lblk-function-block.test.ts pins the ST; this says
// each instance keeps its own time, on a real scan engine.

fn motor() -> Value {
    json!({
        "kind": "lblk",
        "version": 0,
        "pou": "Motor",
        "pouType": "function_block",
        "declarations": "VAR_INPUT\n    start : BOOL;\nEND_VAR\nVAR_OUTPUT\n    running : BOOL;\nEND_VAR",
        "workspace": {"blocks": {"languageVersion": 0, "blocks": [
            set("running", value(json!({
                "type": "plc_on_delay",
                "fields": {"INSTANCE": "timer1", "PT": 2, "UNIT": "s"},
                "inputs": {"IN": get("start")},
            })), None),
        ]}},
    })
}

fn place_motor(instance: &str, start: &str, then: Option<Value>) -> Value {
    let mut block = json!({
        "type": "plc_function_block",
        "extraState": {"pou": "Motor", "inputs": ["start"]},
        "fields": {"INSTANCE": instance},
        "inputs": {"start": get(start)},
    });
    if let Some(then) = then {
        block["next"] = value(then);
    }
    block
}

fn plant() -> Value {
    // Motor_1's output read by the variable block, Motor_2's by the
    // "( running ) of ( Motor_2 )" block - the same name underneath.
    let lamp_b = set(
        "lamp_b",
        value(json!({
            "type": "plc_fb_output",
            "extraState": {"pou": "Motor"},
            "fields": {"OUTPUT": "running", "OF": "Motor_2"},
        })),
        None,
    );
    let lamp_a = set("lamp_a", get("Motor_1.running"), Some(lamp_b));
    json!({
        "kind": "lblk",
        "version": 0,
        "pou": "Plant",
        "pouType": "program",
        "declarations": "VAR\n    a : BOOL;\n    b : BOOL;\n    lamp_a : BOOL;\n    lamp_b : BOOL;\nEND_VAR",
        "workspace": {"blocks": {"languageVersion": 0, "blocks": [
            place_motor("Motor_1", "a", Some(place_motor("Motor_2", "b", Some(lamp_a)))),
        ]}},
    })
}

const LINE_ST: &str = "PROGRAM Line
VAR
    c : BOOL;
    lamp_c : BOOL;
    m : Motor;
END_VAR
m(start := c);
lamp_c := m.running;
END_PROGRAM
";

/// Two programs on one task, and the function block they both place.
fn motor_project(folder: &Path) -> PathBuf {
    let mut config = read_config();
    let task = config["config"]["instances"][0]["task"].clone();
    config["config"]["instances"] = json!([
        {"name": "plant_inst", "pou": "Plant", "task": task},
        {"name": "line_inst", "pou": "Line", "task": task},
    ]);
    std::fs::write(folder.join("wasmplc.json"), config.to_string()).unwrap();
    std::fs::write(folder.join("Motor.lblk"), motor().to_string()).unwrap();
    std::fs::write(folder.join("Plant.lblk"), plant().to_string()).unwrap();
    std::fs::write(folder.join("Line.st"), LINE_ST).unwrap();
    folder.to_path_buf()
}

#[test]
fn test_a_function_block_in_blocks_is_sent_ahead_of_what_places_it() {
    if !generator_or_skip("test_a_function_block_in_blocks_is_sent_ahead_of_what_places_it") {
        return;
    }
    let folder = tempfile::tempdir().unwrap();
    let files = generated(&motor_project(folder.path()));
    let at = |name: &str| {
        files
            .iter()
            .position(|(file, _)| file == name)
            .unwrap_or_else(|| panic!("no {name}"))
    };
    assert!(at("Motor.lblk.st") < at("Line.st"));
    assert!(at("Motor.lblk.st") < at("Plant.lblk.st"));
    let st = file(&files, "Motor.lblk.st");
    assert!(st.starts_with("FUNCTION_BLOCK Motor\n") && st.ends_with("END_FUNCTION_BLOCK\n"));
}

#[test]
fn test_each_instance_of_a_function_block_in_blocks_keeps_its_own_time() {
    scan_engine_binary();
    for_each_compiler(&[], |compiler| {
        if !generator_or_skip("test_each_instance_of_a_function_block_in_blocks_keeps_its_own_time")
        {
            return;
        }
        let folder = tempfile::tempdir().unwrap();
        let mut plc = build(&motor_project(folder.path()), compiler);
        plc.set("a", true).unwrap();
        plc.tick(1).unwrap();
        plc.advance(1.0).unwrap();
        plc.set("b", true).unwrap();
        plc.tick(1).unwrap();
        plc.advance(1.1).unwrap();
        assert_eq!(plc.get("lamp_a").unwrap(), true, "a has been on for 2.1 s");
        assert_eq!(
            plc.get("lamp_b").unwrap(),
            false,
            "b only 1.1 s - Motor_2 keeps its own timer"
        );
        plc.advance(1.0).unwrap();
        assert_eq!(plc.get("lamp_b").unwrap(), true);
        assert_eq!(
            plc.get("lamp_c").unwrap(),
            false,
            "the ST program's instance has not started"
        );
        plc.set("c", true).unwrap();
        plc.tick(1).unwrap();
        plc.advance(2.1).unwrap();
        assert_eq!(
            plc.get("lamp_c").unwrap(),
            true,
            "placed from ST by name, as any library"
        );
    });
}
