//! test_pwm_io.py's direct tests - PWM output channels in io_map.json
//! (spec/pwm.md): a gpio-bus output at a %QW word, compiled as an INT duty
//! and listed under the gpio entry's `pwm` key at the word's own offset.
//!
//! test_pwm_compiles_and_lands_in_the_manifest and
//! test_pwm_only_bus_has_no_bit_runs build through `wasmplc-build`, once
//! per installed compiler.

mod support;

use regex::Regex;
use serde_json::{json, Value};
use wasmplc_toolchain::project_io::{
    generate_global_block, generate_io_manifest, io_globals, output_safe_state_warnings,
    parse_io_map, splice_external_blocks, splice_global_block, SpecError,
};

const FAN: &str = r#"{"owner": "gpio0", "channel": "18", "direction": "output", "kind": "pwm", "at": "%QW4", "freq_hz": 25000, "label": "FAN_SPEED", "pwm_device": "fe20c000.pwm", "pwm_channel": 0}"#;
const LAMP: &str = r#"{"owner": "gpio0", "channel": "5", "label": "gpio0_5", "direction": "output", "at": "%QX0.5"}"#;

fn map(channels: &[&str]) -> Result<Value, SpecError> {
    parse_io_map(&format!(
        r#"{{"version": 0, "buses": [{{"name": "gpio0", "kind": "gpio", "params": {{"chip": "/dev/gpiochip0"}}}}, {{"name": "i2c0", "kind": "i2c"}}], "io_modules": [{{"name": "exp", "bus": "i2c0", "descriptor": "nxp.pcf8574", "driver": "i2c-raw-byte", "params": {{"address": "0x20"}}, "refresh_hz": 50}}], "channels": [{}]}}"#,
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
fn test_pwm_channel_declares_an_int_word() {
    let io_map = map(&[LAMP, FAN]).unwrap();
    let block = generate_global_block(&io_map);
    assert!(block.contains("FAN_SPEED AT %QW4 : INT;"));
    assert!(block.contains("gpio0_5 AT %QX0.5 : BOOL;"));
    let types: Vec<(String, String)> = io_globals(&io_map)
        .into_iter()
        .map(|g| (g.name, g.type_text))
        .collect();
    assert_eq!(
        types,
        [("gpio0_5", "BOOL"), ("FAN_SPEED", "INT")].map(|(n, t)| (n.to_owned(), t.to_owned()))
    );
}

#[test]
fn test_pwm_parse_errors() {
    let cases = [
        (
            r#"{"owner": "gpio0", "channel": "18", "label": "gpio0_18", "direction": "output", "kind": "servo", "at": "%QW4"}"#,
            "kind must be 'digital', 'pwm', 'analog', 'rgb' or 'health'",
        ),
        (
            r#"{"owner": "gpio0", "channel": "18", "label": "gpio0_18", "direction": "input", "kind": "pwm", "at": "%QW4", "freq_hz": 1}"#,
            "a PWM channel is an output",
        ),
        (
            r#"{"owner": "exp", "channel": "pin1", "direction": "output", "kind": "pwm", "at": "%QW4", "freq_hz": 1}"#,
            "belongs to a gpio bus",
        ),
        (
            r#"{"owner": "gpio0", "channel": "18", "label": "gpio0_18", "direction": "output", "kind": "pwm", "at": "%QX4.0", "freq_hz": 1}"#,
            "must be a %QW word",
        ),
        (
            r#"{"owner": "gpio0", "channel": "18", "label": "gpio0_18", "direction": "output", "kind": "pwm", "at": "%QW4"}"#,
            "freq_hz must be an integer",
        ),
        (
            r#"{"owner": "gpio0", "channel": "18", "label": "gpio0_18", "direction": "output", "kind": "pwm", "at": "%QW4", "freq_hz": 0}"#,
            "freq_hz must be an integer",
        ),
        (
            r#"{"owner": "gpio0", "channel": "18", "label": "gpio0_18", "direction": "output", "kind": "pwm", "at": "%QW4", "freq_hz": 100, "pwm_device": "fe20c000.pwm"}"#,
            "needs a pwm_channel",
        ),
    ];
    for (channel, pattern) in cases {
        assert_raises(map(&[channel]), pattern);
    }
}

#[test]
fn test_pwm_word_overlap_is_refused() {
    for other in [
        // a word one byte over shares %QB5
        r#"{"owner": "gpio0", "channel": "19", "label": "gpio0_19", "direction": "output", "kind": "pwm", "at": "%QW5", "freq_hz": 1}"#,
        // a digital output's bit inside the word
        r#"{"owner": "gpio0", "channel": "5", "label": "gpio0_5", "direction": "output", "at": "%QX5.5"}"#,
    ] {
        assert_raises(map(&[FAN, other]), r"overlaps .* at %QB5");
    }
}

#[test]
fn test_on_stop_reaches_the_manifest_only_when_it_holds() {
    let hold = parse_io_map(
        &json!({"version": 0, "buses": [{"name": "gpio0", "kind": "gpio"}], "channels": [
            {"owner": "gpio0", "channel": "18", "label": "gpio0_18", "direction": "output", "kind": "pwm", "at": "%QW0",
             "freq_hz": 100, "on_stop": "hold"},
            {"owner": "gpio0", "channel": "19", "label": "gpio0_19", "direction": "output", "kind": "pwm", "at": "%QW2",
             "freq_hz": 100, "on_stop": "off"}]})
        .to_string(),
    )
    .unwrap();
    assert_eq!(
        hold["channels"][0]["pwm"],
        json!({"freq_hz": 100, "on_stop": "hold"})
    );
    assert_eq!(hold["channels"][1]["pwm"], json!({"freq_hz": 100}));
    assert_raises(
        map(&[
            r#"{"owner": "gpio0", "channel": "18", "label": "gpio0_18", "direction": "output", "kind": "pwm", "at": "%QW4", "freq_hz": 1, "on_stop": "last"}"#,
        ]),
        "on_stop must be 'off' or 'hold'",
    );
}

#[test]
fn test_a_pwm_line_is_the_whole_pin() {
    assert_raises(
        map(&[
            FAN,
            r#"{"owner": "gpio0", "channel": "18", "label": "gpio0_18", "direction": "input", "at": "%IX2.2"}"#,
        ]),
        "that line is a PWM output",
    );
}

#[test]
fn test_digital_bits_still_share_a_byte() {
    map(&[
        LAMP,
        r#"{"owner": "gpio0", "channel": "6", "label": "gpio0_6", "direction": "output", "at": "%QX0.6"}"#,
        FAN,
    ])
    .unwrap();
}

#[test]
fn test_pwm_gets_its_own_safe_state_warning() {
    let warnings = output_safe_state_warnings(&map(&[FAN]).unwrap());
    let [w] = warnings.as_slice() else {
        panic!("one warning: {warnings:?}")
    };
    assert!(
        w.contains("gpio0.18")
            && w.contains("keeps running at the last duty until the runtime restarts")
    );
    assert!(!w.contains("high-impedance"));
}

/// Through a real compiler: the duty is an INT word beside the gpio bus's
/// bit block, the bit run leaves it out, and its offset is the compiled
/// symbol's.
#[test]
fn test_pwm_compiles_and_lands_in_the_manifest() {
    support::for_each_compiler(&[], |compiler| {
        let io_map = map(&[LAMP, FAN]).unwrap();
        let source = "PROGRAM main\n\
                      \x20 FAN_SPEED := 5000;\n\
                      \x20 GPIO0_5 := TRUE;\n\
                      END_PROGRAM\n\n\
                      CONFIGURATION Config0\n\
                      \x20   RESOURCE Res0 ON PLC\n\
                      \x20       TASK t(INTERVAL := T#100ms, PRIORITY := 0);\n\
                      \x20       PROGRAM p0 WITH t : main;\n\
                      \x20   END_RESOURCE\n\
                      END_CONFIGURATION\n";
        let source = splice_external_blocks(
            &splice_global_block(source, &io_map).unwrap(),
            &io_globals(&io_map),
        )
        .unwrap();
        let pi_symbols = support::compiled_symbol_fields(compiler, &source);
        let fan = pi_symbols
            .iter()
            .find(|s| s["path"] == "FAN_SPEED")
            .unwrap_or_else(|| panic!("[{}] no FAN_SPEED", compiler.name));
        assert!(
            fan["size"] == 2 && !fan.contains_key("bit"),
            "[{}] {fan:?}",
            compiler.name
        );

        let manifest = generate_io_manifest(&io_map, &pi_symbols).unwrap();
        let [gpio] = manifest.as_slice() else {
            panic!("[{}] one gpio entry, not {manifest:?}", compiler.name)
        };
        assert_eq!(gpio["outputs"]["lines"], json!([5]), "[{}]", compiler.name);
        assert_eq!(
            gpio["pwm"],
            json!([{"line": 18, "offset": fan["offset"], "freq_hz": 25000,
                    "pwm_device": "fe20c000.pwm", "pwm_channel": 0}]),
            "[{}]",
            compiler.name
        );
    });
}

#[test]
fn test_pwm_only_bus_has_no_bit_runs() {
    support::for_each_compiler(&[], |compiler| {
        let io_map = map(&[r#"{"owner": "gpio0", "channel": "47", "label": "gpio0_47", "direction": "output", "kind": "pwm", "at": "%QW0", "freq_hz": 1000}"#]).unwrap();
        let source = "PROGRAM main\n  GPIO0_47 := 10000;\nEND_PROGRAM\n\
                      CONFIGURATION Config0\n  RESOURCE Res0 ON PLC\n\
                      \x20   TASK t(INTERVAL := T#100ms, PRIORITY := 0);\n    PROGRAM p0 WITH t : main;\n\
                      \x20 END_RESOURCE\nEND_CONFIGURATION\n";
        let source = splice_external_blocks(
            &splice_global_block(source, &io_map).unwrap(),
            &io_globals(&io_map),
        )
        .unwrap();
        let manifest =
            generate_io_manifest(&io_map, &support::compiled_symbol_fields(compiler, &source))
                .unwrap();
        let [gpio] = manifest.as_slice() else {
            panic!("[{}] one gpio entry, not {manifest:?}", compiler.name)
        };
        assert!(
            gpio.get("outputs").is_none() && gpio.get("inputs").is_none(),
            "[{}] {gpio}",
            compiler.name
        );
        // No pwm_device: a runtime that picks its own channel (LEDC) needs none.
        assert_eq!(
            gpio["pwm"],
            json!([{"line": 47, "offset": 0, "freq_hz": 1000}]),
            "[{}]",
            compiler.name
        );
    });
}
