//! test_analog_io.py's direct tests - analog input channels in
//! io_map.json (spec/analog.md): a gpio-bus input at a %IW word, compiled
//! as an INT in millivolts and listed under the gpio entry's `analog` key.
//!
//! test_analog_compiles_and_lands_in_the_manifest builds through
//! `wasmplc-build`, once per installed compiler.

mod support;

use regex::Regex;
use serde_json::{json, Value};
use wasmplc_toolchain::project_io::{
    generate_global_block, generate_io_manifest, io_globals, parse_io_map, splice_external_blocks,
    splice_global_block, SpecError,
};

const LEVEL: &str = r#"{"owner": "onboard", "channel": "4", "direction": "input", "kind": "analog", "at": "%IW8", "label": "LEVEL_MV"}"#;
const BUTTON: &str = r#"{"owner": "onboard", "channel": "2", "label": "onboard_2", "direction": "input", "at": "%IX0.2"}"#;

fn map(channels: &[&str]) -> Result<Value, SpecError> {
    parse_io_map(&format!(
        r#"{{"version": 0, "buses": [{{"name": "onboard", "kind": "gpio", "params": {{"chip": "soc"}}}}, {{"name": "i2c0", "kind": "i2c"}}], "io_modules": [{{"name": "exp", "bus": "i2c0", "descriptor": "nxp.pcf8574", "driver": "i2c-raw-byte", "params": {{"address": "0x20"}}, "refresh_hz": 50}}], "channels": [{}]}}"#,
        channels.join(", ")
    ))
}

fn assert_raises<T: std::fmt::Debug>(result: Result<T, SpecError>, pattern: &str) {
    let error = result.expect_err("a SpecError");
    let re = Regex::new(pattern).unwrap();
    assert!(
        re.is_match(error.message()),
        "{pattern:?} not in {:?}",
        error.message()
    );
}

#[test]
fn test_analog_channel_declares_an_int_word() {
    let io_map = map(&[BUTTON, LEVEL]).unwrap();
    assert!(generate_global_block(&io_map).contains("LEVEL_MV AT %IW8 : INT;"));
    let level = io_globals(&io_map)
        .into_iter()
        .find(|g| g.name == "LEVEL_MV")
        .unwrap();
    assert_eq!(level.type_text, "INT");
}

#[test]
fn test_analog_parse_errors() {
    let cases = [
        (
            r#"{"owner": "onboard", "channel": "4", "label": "onboard_4", "direction": "output", "kind": "analog", "at": "%QW8"}"#,
            "analog outputs are not supported yet",
        ),
        (
            r#"{"owner": "exp", "channel": "pin1", "direction": "input", "kind": "analog", "at": "%IW8"}"#,
            "belongs to a gpio bus",
        ),
        (
            r#"{"owner": "onboard", "channel": "4", "label": "onboard_4", "direction": "input", "kind": "analog", "at": "%IX8.0"}"#,
            "must be a %IW word",
        ),
    ];
    for (channel, pattern) in cases {
        assert_raises(map(&[channel]), pattern);
    }
}

#[test]
fn test_an_analog_line_is_the_whole_pin() {
    assert_raises(
        map(&[
            LEVEL,
            r#"{"owner": "onboard", "channel": "4", "label": "onboard_4", "direction": "output", "at": "%QX0.4"}"#,
        ]),
        "that line is an analog input, so it cannot also be a digital output",
    );
    assert_raises(
        map(&[
            LEVEL,
            r#"{"owner": "onboard", "channel": "4", "label": "onboard_4", "direction": "output", "kind": "pwm", "at": "%QW2", "freq_hz": 50}"#,
        ]),
        "that line is an analog input, so it cannot also be a PWM output",
    );
}

#[test]
fn test_analog_word_overlap_is_refused() {
    assert_raises(
        map(&[
            LEVEL,
            r#"{"owner": "onboard", "channel": "5", "label": "onboard_5", "direction": "input", "kind": "analog", "at": "%IW9"}"#,
        ]),
        r"overlaps .* at %IB9",
    );
    assert_raises(
        map(&[
            LEVEL,
            r#"{"owner": "onboard", "channel": "6", "label": "onboard_6", "direction": "input", "at": "%IX8.6"}"#,
        ]),
        r"overlaps .* at %IB8",
    );
}

const LED: &str = r#"{"owner": "onboard", "channel": "47", "label": "onboard_47", "direction": "output", "kind": "pwm", "at": "%QW0", "freq_hz": 1000}"#;

#[test]
fn test_analog_compiles_and_lands_in_the_manifest() {
    support::for_each_compiler(&[], |compiler| {
        let io_map = map(&[BUTTON, LEVEL, LED]).unwrap();
        let source = "PROGRAM main\n  VAR full : BOOL; END_VAR\n  full := LEVEL_MV > 2000 AND onboard_2;\n\
                      \x20 onboard_47 := LEVEL_MV;\nEND_PROGRAM\n\
                      CONFIGURATION Config0\n  RESOURCE Res0 ON PLC\n\
                      \x20   TASK t(INTERVAL := T#100ms, PRIORITY := 0);\n    PROGRAM p0 WITH t : main;\n\
                      \x20 END_RESOURCE\nEND_CONFIGURATION\n";
        let source = splice_external_blocks(
            &splice_global_block(source, &io_map).unwrap(),
            &io_globals(&io_map),
        )
        .unwrap();
        let pi_symbols = support::compiled_symbol_fields(compiler, &source);
        let level = pi_symbols
            .iter()
            .find(|s| s["path"] == "LEVEL_MV")
            .unwrap_or_else(|| panic!("[{}] no LEVEL_MV", compiler.name));
        assert!(
            level["size"] == 2 && !level.contains_key("bit"),
            "[{}] {level:?}",
            compiler.name
        );
        let manifest = generate_io_manifest(&io_map, &pi_symbols).unwrap();
        let [gpio] = manifest.as_slice() else {
            panic!("[{}] one gpio entry, not {manifest:?}", compiler.name)
        };
        assert_eq!(gpio["inputs"]["lines"], json!([2]), "[{}]", compiler.name);
        assert_eq!(
            gpio["analog"],
            json!([{"line": 4, "offset": level["offset"]}]),
            "[{}]",
            compiler.name
        );
        assert_eq!(gpio["pwm"][0]["line"], 47, "[{}]", compiler.name);
    });
}
