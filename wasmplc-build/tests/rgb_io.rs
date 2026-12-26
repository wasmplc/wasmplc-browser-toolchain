//! test_rgb_io.py's project_io tests - RGB LED channels in io_map.json
//! (wasmplc/spec/rgb.md): a gpio-bus output at a %QD double word, declared
//! as a DWORD 16#RRGGBB and listed under the gpio entry's `rgb` key.
//!
//! Its capability checks are in wasmplc_capabilities.rs.

use regex::Regex;
use serde_json::{json, Value};
use wasmplc_modkit::gen_layout::Field;
use wasmplc_toolchain::project_io::{
    generate_global_block, generate_io_manifest, io_globals, output_safe_state_warnings,
    parse_io_map, SpecError,
};

const PIXEL: &str = r#"{"owner": "onboard", "channel": "38", "direction": "output", "kind": "rgb", "at": "%QD4", "label": "STATUS_RGB"}"#;
const LED: &str = r#"{"owner": "onboard", "channel": "47", "label": "onboard_47", "direction": "output", "at": "%QX0.0"}"#;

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

fn symbols(list: Value) -> Vec<Field> {
    list.as_array()
        .unwrap()
        .iter()
        .map(|s| s.as_object().unwrap().clone())
        .collect()
}

#[test]
fn test_an_rgb_led_declares_a_dword() {
    let io_map = map(&[LED, PIXEL]).unwrap();
    assert!(generate_global_block(&io_map).contains("STATUS_RGB AT %QD4 : DWORD;"));
    let pixel = io_globals(&io_map)
        .into_iter()
        .find(|g| g.name == "STATUS_RGB")
        .unwrap();
    assert_eq!(pixel.type_text, "DWORD");
}

#[test]
fn test_an_rgb_led_lands_in_the_manifest_at_its_offset() {
    let button = r#"{"owner": "onboard", "channel": "2", "label": "onboard_2", "direction": "input", "at": "%IX0.2"}"#;
    let io_map = map(&[button, PIXEL]).unwrap();
    // What the compiler gives back: the button's bit, and the colour's 4 bytes.
    let syms = symbols(json!([
        {"path": "CONFIG0.ONBOARD_2", "offset": 0, "size": 1, "bit": 2},
        {"path": "CONFIG0.STATUS_RGB", "offset": 4, "size": 4},
    ]));
    let entries = generate_io_manifest(&io_map, &syms).unwrap();
    let [gpio] = entries.as_slice() else {
        panic!("one entry: {entries:?}")
    };
    assert_eq!(gpio["inputs"]["lines"], json!([2]));
    assert_eq!(gpio["rgb"], json!([{"line": 38, "offset": 4}]));
}

#[test]
fn test_a_colour_that_did_not_compile_to_four_bytes_is_refused() {
    assert_raises(
        generate_io_manifest(
            &map(&[PIXEL]).unwrap(),
            &symbols(json!([{"path": "CONFIG0.STATUS_RGB", "offset": 4, "size": 2}])),
        ),
        "4-byte double word",
    );
}

#[test]
fn test_rgb_parse_errors() {
    let cases = [
        (
            r#"{"owner": "onboard", "channel": "38", "label": "onboard_38", "direction": "input", "kind": "rgb", "at": "%QD4"}"#,
            "an RGB LED is an output",
        ),
        (
            r#"{"owner": "exp", "channel": "pin1", "direction": "output", "kind": "rgb", "at": "%QD4"}"#,
            "belongs to a gpio bus",
        ),
        (
            r#"{"owner": "onboard", "channel": "38", "label": "onboard_38", "direction": "output", "kind": "rgb", "at": "%QW4"}"#,
            "must be a %QD double word",
        ),
    ];
    for (channel, pattern) in cases {
        assert_raises(map(&[channel]), pattern);
    }
}

#[test]
fn test_an_rgb_line_is_the_whole_pin() {
    assert_raises(
        map(&[
            PIXEL,
            r#"{"owner": "onboard", "channel": "38", "label": "onboard_38", "direction": "input", "at": "%IX4.6"}"#,
        ]),
        "that line is an RGB LED, so it cannot also be a digital input",
    );
}

#[test]
fn test_all_four_bytes_of_the_colour_are_its_own() {
    // %QD4 is bytes 4-7: a word at 6 or a bit in byte 7 would share them.
    assert_raises(
        map(&[
            PIXEL,
            r#"{"owner": "onboard", "channel": "47", "label": "onboard_47", "direction": "output", "kind": "pwm", "at": "%QW6", "freq_hz": 1000}"#,
        ]),
        r"overlaps .* at %QB6",
    );
    assert_raises(
        map(&[
            PIXEL,
            r#"{"owner": "onboard", "channel": "47", "label": "onboard_47", "direction": "output", "at": "%QX7.1"}"#,
        ]),
        r"overlaps .* at %QB7",
    );
    map(&[
        PIXEL,
        r#"{"owner": "onboard", "channel": "47", "label": "onboard_47", "direction": "output", "at": "%QX8.0"}"#,
    ])
    .unwrap();
}

#[test]
fn test_it_warns_that_the_led_stays_lit() {
    let warnings: Vec<String> = output_safe_state_warnings(&map(&[PIXEL]).unwrap())
        .into_iter()
        .filter(|w| w.contains("RGB"))
        .collect();
    let [warning] = warnings.as_slice() else {
        panic!("one warning: {warnings:?}")
    };
    assert!(warning.contains("onboard.38") && warning.contains("keeps the last colour"));
}
