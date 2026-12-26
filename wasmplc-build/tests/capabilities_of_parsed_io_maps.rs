//! The halves of test_controller_check.py and test_pwm_platform.py that
//! hand project_io.parse_io_map's result to wasmplc_capabilities: here
//! with the real parse. wasmplc_capabilities.rs checks the capability
//! module on the parse results written out; these check that the parse
//! gives exactly those, and that the needs agree.
//!
//! test_controller_check.py's tests through build.py come with the
//! build's port.

use serde_json::{json, Map, Value};
use wasmplc_toolchain::project_io::parse_io_map;
use wasmplc_toolchain::wasmplc_capabilities::{check, controller_capabilities, project_needs};

fn controller_check_io_map() -> Value {
    parse_io_map(
        r#"{"version": 0, "buses": [{"name": "gpio0", "kind": "gpio", "params": {"chip": "/dev/gpiochip0"}}, {"name": "i2c0", "kind": "i2c", "params": {"device": "/dev/i2c-1"}}], "io_modules": [], "channels": []}"#,
    )
    .unwrap()
}

fn object(v: Value) -> Map<String, Value> {
    v.as_object().unwrap().clone()
}

fn codes(target: &Map<String, Value>, io_map: &Value) -> Vec<String> {
    let needs = project_needs(Some(io_map));
    check(target, None, Some(&needs))
        .into_iter()
        .map(|f| f.code)
        .collect()
}

#[test]
fn test_the_parse_is_what_the_capability_tests_assume() {
    assert_eq!(
        controller_check_io_map(),
        json!({"buses": {"gpio0": {"kind": "gpio", "params": {"chip": "/dev/gpiochip0"}},
                         "i2c0": {"kind": "i2c", "params": {"device": "/dev/i2c-1"}}},
               "io_modules": {}, "channels": []})
    );
}

#[test]
fn test_project_needs_come_from_the_io_map() {
    assert_eq!(
        Value::Object(project_needs(Some(&controller_check_io_map()))),
        json!({"buses": ["gpio", "i2c"]})
    );
    assert_eq!(project_needs(None), Map::new());
}

#[test]
fn test_a_project_using_a_bus_its_controller_lacks_is_a_finding() {
    let target = controller_capabilities(&object(json!({"buses": [{"kind": "gpio"}]})));
    let needs = project_needs(Some(&controller_check_io_map()));
    let found = check(&target, None, Some(&needs));
    assert_eq!(
        found.iter().map(|f| f.code.as_str()).collect::<Vec<_>>(),
        ["BUS_UNSUPPORTED"]
    );
    assert!(found[0].message.contains("i2c"));
}

#[test]
fn test_a_matching_controller_says_nothing() {
    let target = controller_capabilities(&object(
        json!({"buses": [{"kind": "gpio"}, {"kind": "i2c"}]}),
    ));
    assert!(codes(&target, &controller_check_io_map()).is_empty());
}

#[test]
fn test_needs_from_a_raw_and_a_parsed_map_agree() {
    let raw = json!({"version": 0, "buses": [{"name": "gpio0", "kind": "gpio", "params": {"chip": "soc"}}],
        "io_modules": [], "channels": [{"owner": "gpio0", "channel": "18", "label": "gpio0_18",
        "direction": "output", "kind": "pwm", "at": "%QW0", "freq_hz": 25000,
        "pwm_device": "fe20c000.pwm", "pwm_channel": 0}]});
    let parsed = parse_io_map(&raw.to_string()).unwrap();
    let want = json!([{"line": 18, "freq_hz": 25000, "device": "fe20c000.pwm", "channel": 0}]);
    assert_eq!(project_needs(Some(&raw))["pwm"], want);
    assert_eq!(project_needs(Some(&parsed))["pwm"], want);
    // PWM lines are gpio lines too, for the power-fail pin check.
    assert!(project_needs(Some(&raw))["gpio_lines"]
        .as_array()
        .unwrap()
        .contains(&json!(["soc", 18])));
}

#[test]
fn test_analog_needs_from_a_parsed_map() {
    let raw = json!({"version": 0, "buses": [{"name": "onboard", "kind": "gpio", "params": {"chip": "soc"}}],
        "io_modules": [], "channels": [{"owner": "onboard", "channel": "2", "label": "onboard_2",
        "direction": "input", "kind": "analog", "at": "%IW0"}]});
    let parsed = parse_io_map(&raw.to_string()).unwrap();
    assert_eq!(project_needs(Some(&parsed))["analog"], json!([2]));
}
