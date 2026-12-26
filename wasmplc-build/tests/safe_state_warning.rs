//! test_safe_state_warning.py - "what do these outputs do if the
//! controller stops?", answered at build time (spec/drivers.md §5a,
//! DEPLOYMENT.md "Outputs when the controller dies").
//!
//! Answerable from io_map alone, which is the point: the toolchain never
//! reads the catalog, so the bus kind and the device's driver/params have
//! to carry it. Advisory only - a build must never fail over this, because
//! plenty of devices genuinely do not care.

use serde_json::Value;
use wasmplc_toolchain::project_io::{output_safe_state_warnings, parse_io_map};

fn map(devices: &str, channels: &str) -> Value {
    parse_io_map(&format!(
        r#"{{"version": 0, "buses": [{{"name": "gpio0", "kind": "gpio", "params": {{"chip": "/dev/gpiochip0"}}}}, {{"name": "i2c0", "kind": "i2c", "params": {{"device": "/dev/i2c-1"}}}}], "io_modules": [{devices}], "channels": [{channels}]}}"#
    ))
    .unwrap()
}

const DQ: &str = r#"{"name": "dq", "bus": "i2c0", "descriptor": "raspihats.dq5rly", "driver": "i2c-raspihats", "params": {"address": "0x50"}, "refresh_hz": 50}"#;
const DQ_NO_CWDT: &str = r#"{"name": "held", "bus": "i2c0", "descriptor": "raspihats.dq5rly", "driver": "i2c-raspihats", "params": {"address": "0x51", "cwdt_enabled": false}, "refresh_hz": 50}"#;
const EXPANDER: &str = r#"{"name": "exp", "bus": "i2c0", "descriptor": "microchip.mcp23008", "driver": "i2c-regmap", "params": {"address": "0x20", "write_register": 10}, "refresh_hz": 50}"#;

#[test]
fn test_gpio_outputs_are_flagged() {
    let w = output_safe_state_warnings(&map(
        "",
        r#"{"owner": "gpio0", "channel": "line0", "label": "gpio0_line0", "direction": "output", "at": "%QX0.0"},{"owner": "gpio0", "channel": "line1", "label": "gpio0_line1", "direction": "output", "at": "%QX0.1"}"#,
    ));
    assert_eq!(w.len(), 1);
    assert!(w[0].contains("2 output(s)") && w[0].contains("gpio0.line0"));
    // The hazard is the specific one, not a vague "be careful": high-Z is
    // not off, and a pull-up on an active-low input energizes.
    assert!(w[0].contains("high-impedance") && w[0].contains("energizes"));
}

#[test]
fn test_inputs_are_never_flagged() {
    assert!(output_safe_state_warnings(&map(
        "",
        r#"{"owner": "gpio0", "channel": "line2", "label": "gpio0_line2", "direction": "input", "at": "%IX0.2"}"#,
    ))
    .is_empty());
}

#[test]
fn test_a_watchdogged_board_is_silent() {
    // The good case must produce NO warning, or the warning becomes noise
    // that gets filtered out - which costs exactly the projects it is for.
    assert!(output_safe_state_warnings(&map(
        DQ,
        r#"{"owner": "dq", "channel": "relay0", "direction": "output", "at": "%QX0.0"}"#,
    ))
    .is_empty());
}

#[test]
fn test_a_board_with_the_watchdog_turned_off_is_flagged() {
    let w = output_safe_state_warnings(&map(
        DQ_NO_CWDT,
        r#"{"owner": "held", "channel": "relay0", "direction": "output", "at": "%QX0.0"}"#,
    ));
    assert!(w.len() == 1 && w[0].contains("watchdog is disabled"));
}

#[test]
fn test_a_driver_with_no_failsafe_is_flagged() {
    let w = output_safe_state_warnings(&map(
        EXPANDER,
        r#"{"owner": "exp", "channel": "pin0", "direction": "output", "at": "%QX0.0"}"#,
    ));
    assert!(w.len() == 1 && w[0].contains("i2c-regmap"));
}

#[test]
fn test_reasons_are_grouped_not_repeated_per_channel() {
    // A 16-output board must not produce 16 lines.
    let chans: Vec<String> = (0..8)
        .map(|i| {
            format!(
                r#"{{"owner": "gpio0", "channel": "line{i}", "label": "gpio0_line{i}", "direction": "output", "at": "%QX0.{i}"}}"#
            )
        })
        .collect();
    let w = output_safe_state_warnings(&map("", &chans.join(",")));
    assert_eq!(w.len(), 1);
    assert!(w[0].contains("8 output(s)"));
    assert!(
        w[0].contains("and 2 more"),
        "long lists should be truncated, not dumped"
    );
}
