//! wasmplc_capabilities, as the Python tests that import it check it:
//! test_descriptor_pins.py (the toolchain's own reading of a descriptor
//! that names its pins), the module-level half of test_controller_check.py,
//! test_pwm_platform.py and the capability checks of test_rgb_io.py.
//!
//! Where the Python test parsed an io_map with project_io.parse_io_map,
//! the map here is what parse_io_map returned for it, written out: the
//! check is of this module, not of that one.

use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};
use wasmplc_toolchain::wasmplc_capabilities::{
    analog_of_io, check, controller_capabilities, expand_pins, from_console_line, gpio_lines_of_io,
    project_needs, pwm_of_io, rgb_of_io, Finding,
};
use yaml_rust2::{Yaml, YamlLoader};

/// The engineering server's checkout, whose files these tests read as they
/// are (its catalog, its capability vectors): `WASMPLC_SERVER_DIR`, or
/// `wasmplc-server` beside this repository, as a workspace has it. The
/// toolchain was a folder of that repository until 2026-12-26.
fn server_dir() -> PathBuf {
    std::env::var_os("WASMPLC_SERVER_DIR")
        .filter(|named| !named.is_empty())
        .map_or_else(
            || PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../wasmplc-server"),
            PathBuf::from,
        )
}

/// Where the catalog is: the server's repository.
fn repo() -> PathBuf {
    server_dir()
}

fn as_json(yaml: &Yaml) -> Value {
    match yaml {
        Yaml::Real(text) => json!(text.parse::<f64>().expect("a real number")),
        Yaml::Integer(number) => json!(number),
        Yaml::String(text) => json!(text),
        Yaml::Boolean(flag) => json!(flag),
        Yaml::Array(items) => Value::Array(items.iter().map(as_json).collect()),
        Yaml::Hash(members) => {
            let mut object = Map::new();
            for (key, member) in members {
                let key = match key {
                    Yaml::String(text) => text.clone(),
                    Yaml::Integer(number) => number.to_string(),
                    other => panic!("a key that is no text: {other:?}"),
                };
                object.insert(key, as_json(member));
            }
            Value::Object(object)
        }
        Yaml::Null => Value::Null,
        other => panic!("not plain YAML: {other:?}"),
    }
}

/// A descriptor as build.py reads it: YAML 1.2, safe.
fn load(path: &Path) -> Map<String, Value> {
    let text = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{path:?}: {e}"));
    let documents = YamlLoader::load_from_str(&text).expect("YAML");
    match as_json(&documents[0]) {
        Value::Object(object) => object,
        other => panic!("not a mapping: {other}"),
    }
}

fn shipped(controller_id: &str) -> Map<String, Value> {
    load(&repo().join(format!("catalog/controllers/{controller_id}.yaml")))
}

/// Whole, as build.py reads it: a board on a module (the 3PDDB on the
/// ESP32-S3 N8) states no buses, and takes its platform's.
fn descriptor_capabilities(name: &str) -> Map<String, Value> {
    let mut doc = shipped(name);
    if !doc.contains_key("buses") {
        if let Some(Value::String(platform)) = doc.get("platform").cloned() {
            let platform_doc = load(&repo().join(format!("catalog/platforms/{platform}.yaml")));
            doc.insert("buses".to_owned(), platform_doc["buses"].clone());
        }
    }
    controller_capabilities(&doc)
}

fn object(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(object) => object,
        other => panic!("not an object: {other}"),
    }
}

fn codes(findings: &[Finding]) -> Vec<&str> {
    findings
        .iter()
        .map(|finding| finding.code.as_str())
        .collect()
}

fn check_needs(target: &Map<String, Value>, needs: &Map<String, Value>) -> Vec<Finding> {
    check(target, None, Some(needs))
}

fn check_map(target: &Map<String, Value>, io_map: &Value) -> Vec<Finding> {
    check_needs(target, &project_needs(Some(io_map)))
}

fn capabilities_of_line(line: &str) -> Map<String, Value> {
    object(from_console_line(line).expect("a caps line")["capabilities"].clone())
}

// ---- test_descriptor_pins.py ------------------------------------------------

fn stm() -> Map<String, Value> {
    object(json!({
        "buses": [
            {"kind": "gpio", "pin_prefix": "P",
             "pins": [{"port": "A", "pin": 0, "aliases": ["A0"]},
                      {"port": "B", "pin": 8},
                      {"port": "B", "pin": 9},
                      {"port": "I", "pin": 1, "aliases": ["D13", "LED"]},
                      {"port": "I", "pin": 11}],
             "pwm": {"channels": 2, "pins": {"PA0": 5, "PB8": 4}},
             "analog": {"pins": ["PA0"], "max_mv": 3300}},
            {"kind": "i2c", "claims": {"pins": ["PB8", "PB9"]}},
        ]
    }))
}

#[test]
fn test_a_pin_with_a_port_is_its_place_in_the_list() {
    let expanded = expand_pins(&stm());
    let (gpio, i2c) = (&expanded["buses"][0], &expanded["buses"][1]);
    // Not port * 16 + pin, which put the LED (PI1) at %QX16.1 (florin,
    // 2026-12-08).
    assert_eq!(gpio["lines"], json!([0, 1, 2, 3, 4]));
    assert_eq!(gpio["pwm"]["lines"], json!({"0": 5, "1": 4}));
    assert_eq!(gpio["analog"]["lines"], json!([0]));
    assert_eq!(i2c["claims"]["gpio_lines"], json!([1, 2]));
}

#[test]
fn test_a_board_with_no_ports_is_its_pin_numbers_under_its_prefix() {
    let pi = object(json!({"buses": [
        {"kind": "gpio", "pin_prefix": "GPIO",
         "pins": [{"pin": 2}, {"pin": 3}, {"pin": 17, "aliases": ["header pin 11"]}],
         "pwm": {"channels": 1, "pins": {"GPIO17": 0}}},
        {"kind": "i2c", "claims": {"pins": ["GPIO2", "GPIO3"]}}]}));
    let expanded = expand_pins(&pi);
    let (gpio, i2c) = (&expanded["buses"][0], &expanded["buses"][1]);
    assert_eq!(gpio["lines"], json!([2, 3, 17]));
    assert_eq!(gpio["pwm"]["lines"], json!({"17": 0}));
    assert_eq!(i2c["claims"]["gpio_lines"], json!([2, 3]));
}

#[test]
fn test_no_prefix_is_gpio_and_a_lower_case_port_is_the_same_port() {
    let doc = object(
        json!({"buses": [{"kind": "gpio", "pins": [{"pin": 5}, {"port": "i", "pin": 1}],
                                        "analog": {"pins": ["GPIO5", "GPIOI1"]}}]}),
    );
    let expanded = expand_pins(&doc);
    let gpio = &expanded["buses"][0];
    assert_eq!(gpio["lines"], json!([5, 1]));
    assert_eq!(gpio["analog"]["lines"], json!([5, 1]));
}

#[test]
fn test_a_name_that_is_no_pin_is_left_out_and_nothing_is_raised() {
    // The server refuses it on save; a build reading a file by hand goes
    // on with what it can read.
    let mut doc = Value::Object(stm());
    doc["buses"][0]["analog"]["pins"] = json!(["PA0", "PA1"]);
    doc["buses"][0]["pwm"]["pins"]["D13"] = json!(1); // an alias is not a name
    doc["buses"][1]["claims"]["pins"] = json!(["PB8", "PB10"]);
    let expanded = expand_pins(&object(doc));
    let (gpio, i2c) = (&expanded["buses"][0], &expanded["buses"][1]);
    assert_eq!(gpio["analog"]["lines"], json!([0]));
    assert_eq!(gpio["pwm"]["lines"], json!({"0": 5, "1": 4}));
    assert_eq!(i2c["claims"]["gpio_lines"], json!([1]));
}

#[test]
fn test_the_descriptor_given_is_not_changed_and_a_second_reading_is_the_same() {
    let before = stm();
    let given = stm();
    let once = expand_pins(&given);
    assert_eq!(given, before);
    // A parse the server already expanded comes through as it was.
    assert_eq!(expand_pins(&once), once);
}

#[test]
fn test_a_bus_that_lists_no_pins_keeps_its_numbers() {
    let esp = object(
        json!({"buses": [{"kind": "gpio", "lines": [1, 2, 38], "pwm": {"channels": 8},
                                        "analog": {"lines": [1, 2]}},
                                       {"kind": "i2c", "claims": {"gpio_lines": [8, 9]}}]}),
    );
    assert_eq!(expand_pins(&esp), esp);
}

#[test]
fn test_the_capabilities_of_a_board_that_names_its_pins_are_in_numbers() {
    let got = controller_capabilities(&stm());
    // Python's int keys, as JSON writes them.
    assert_eq!(got["pwm"]["lines"], json!({"0": 5, "1": 4}));
    assert_eq!(got["analog"], json!({"lines": [0], "max_mv": 3300}));
}

#[test]
fn test_the_shipped_stm32_read_by_the_build_tool_gives_the_firmwares_numbers() {
    // Read as the build tool reads it (wasmplc-build: YAML, no server).
    let expanded = expand_pins(&shipped("st.stm32f746g-disco"));
    let disco = expanded["buses"].as_array().expect("buses");
    let gpio = &disco[0];
    assert!(shipped("st.stm32f746g-disco")["buses"][0]
        .get("lines")
        .is_none());
    assert_eq!(gpio["lines"], json!((0..23).collect::<Vec<_>>()));
    assert_eq!(gpio["analog"]["lines"], json!([0, 14, 13, 12, 11, 10]));
    let i2c = disco
        .iter()
        .find(|bus| bus["kind"] == "i2c")
        .expect("an i2c bus");
    assert_eq!(i2c["claims"]["gpio_lines"], json!([4, 5]));
    let pwm = &controller_capabilities(&shipped("st.stm32f746g-disco"))["pwm"];
    assert_eq!(
        pwm["lines"],
        json!({"1": 1, "2": 2, "3": 3, "8": 3, "9": 3, "4": 4, "5": 4, "18": 5, "0": 5,
               "20": 8, "10": 10, "11": 11, "17": 12, "6": 12, "7": 12, "12": 13, "13": 14})
    );
}

#[test]
fn test_the_shipped_raspberry_pi_4_read_by_the_build_tool() {
    let expanded = expand_pins(&shipped("raspberrypi.rpi4"));
    let buses = expanded["buses"].as_array().expect("buses");
    let gpio = buses
        .iter()
        .find(|bus| bus["kind"] == "gpio")
        .expect("gpio");
    assert_eq!(gpio["lines"], json!((2..28).collect::<Vec<_>>()));
    let claiming = buses
        .iter()
        .find(|bus| bus.get("claims").is_some_and(|claims| !claims.is_null()))
        .expect("a bus that claims pins");
    assert_eq!(claiming["claims"]["gpio_lines"], json!([2, 3]));
    assert_eq!(
        controller_capabilities(&shipped("raspberrypi.rpi4"))["pwm"]["lines"],
        json!({"12": 0, "18": 0, "13": 1, "19": 1})
    );
}

// ---- test_controller_check.py (the module's half) ---------------------------

/// What project_io.parse_io_map returned for the test's map.
fn controller_check_io_map() -> Value {
    json!({"buses": {"gpio0": {"kind": "gpio", "params": {"chip": "/dev/gpiochip0"}},
                     "i2c0": {"kind": "i2c", "params": {"device": "/dev/i2c-1"}}},
           "io_modules": {}, "channels": []})
}

fn gpio_only() -> Map<String, Value> {
    object(json!({"buses": [{"kind": "gpio"}]}))
}

fn both() -> Map<String, Value> {
    object(json!({"buses": [{"kind": "gpio"}, {"kind": "i2c"}]}))
}

#[test]
fn test_a_descriptor_answers_only_what_it_knows() {
    // Buses and nothing else. A descriptor cannot speak for the firmware
    // flashed onto a board, so it must not appear to.
    assert_eq!(
        Value::Object(controller_capabilities(&both())),
        json!({"buses": ["gpio", "i2c"]})
    );
    assert_eq!(controller_capabilities(&Map::new()), Map::new());
    assert!(!controller_capabilities(&both()).contains_key("artifact"));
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
    let found = check_map(
        &controller_capabilities(&gpio_only()),
        &controller_check_io_map(),
    );
    assert_eq!(codes(&found), ["BUS_UNSUPPORTED"]);
    assert!(found[0].message.contains("i2c"));
}

#[test]
fn test_a_matching_controller_says_nothing() {
    assert!(check_map(
        &controller_capabilities(&both()),
        &controller_check_io_map()
    )
    .is_empty());
}

// ---- test_pwm_platform.py -----------------------------------------------------

/// One PWM output: its line, its frequency, and the device and channel
/// it is wired to, if any.
type PwmOutput<'a> = (i64, i64, Option<(&'a str, i64)>);

/// pwm: (line, freq[, device, channel]) per PWM channel.
fn pwm_map(outputs: &[PwmOutput]) -> Value {
    let bus = "gpio0";
    let channels: Vec<Value> = outputs
        .iter()
        .enumerate()
        .map(|(i, (line, freq, device))| {
            let mut channel = json!({"owner": bus, "channel": line.to_string(),
                                     "label": format!("{bus}_{line}"), "direction": "output",
                                     "kind": "pwm", "at": format!("%QW{}", 2 * i), "freq_hz": freq});
            if let Some((device, number)) = device {
                channel["pwm_device"] = json!(device);
                channel["pwm_channel"] = json!(number);
            }
            channel
        })
        .collect();
    json!({"version": 0, "buses": [{"name": bus, "kind": "gpio", "params": {"chip": "soc"}}],
           "io_modules": [], "channels": channels})
}

fn plain(lines_and_frequencies: &[(i64, i64)]) -> Value {
    let outputs: Vec<_> = lines_and_frequencies
        .iter()
        .map(|(line, freq)| (*line, *freq, None))
        .collect();
    pwm_map(&outputs)
}

const PI4_PWM: &str = "fe20c000.pwm";

fn pi4() -> Map<String, Value> {
    descriptor_capabilities("raspberrypi.rpi4")
}

fn s3() -> Map<String, Value> {
    descriptor_capabilities("raspihats.esp32s3-3pddb")
}

fn pi5() -> Map<String, Value> {
    descriptor_capabilities("raspberrypi.rpi5")
}

fn pwm_codes(target: &Map<String, Value>, io_map: &Value) -> Vec<String> {
    check_map(target, io_map)
        .into_iter()
        .map(|finding| finding.code)
        .collect()
}

#[test]
fn test_descriptor_tables() {
    let (pi4, s3, pi5) = (pi4(), s3(), pi5());
    assert_eq!(
        pi4["pwm"]["lines"],
        json!({"12": 0, "18": 0, "13": 1, "19": 1})
    );
    assert_eq!(pi4["pwm"]["device"], json!(PI4_PWM));
    assert!(
        s3["pwm"]["channels"] == json!(8)
            && s3["pwm"]["frequencies"] == json!(4)
            && s3["pwm"].get("lines").is_none()
    );
    assert!(!pi5.contains_key("pwm")); // untested, so not known - not "none"
}

#[test]
fn test_needs_from_a_raw_and_a_parsed_map_agree() {
    let raw = pwm_map(&[(18, 25000, Some((PI4_PWM, 0)))]);
    // What project_io.parse_io_map returned for `raw`.
    let parsed = json!({"buses": {"gpio0": {"kind": "gpio", "params": {"chip": "soc"}}},
        "io_modules": {}, "channels": [{"owner": "gpio0", "channel": "18", "direction": "output",
        "at": "%QW0", "field_name": "gpio0_18", "label": "gpio0_18", "symbol_name": "gpio0_18",
        "kind": "pwm", "pwm": {"freq_hz": 25000, "pwm_device": "fe20c000.pwm", "pwm_channel": 0}}]});
    let want = json!([{"line": 18, "freq_hz": 25000, "device": PI4_PWM, "channel": 0}]);
    assert_eq!(project_needs(Some(&raw))["pwm"], want);
    assert_eq!(project_needs(Some(&parsed))["pwm"], want);
    // PWM lines are gpio lines too, for the power-fail pin check.
    let gpio_lines = project_needs(Some(&raw))["gpio_lines"].clone();
    assert!(gpio_lines
        .as_array()
        .expect("lines")
        .contains(&json!(["soc", 18])));
}

#[test]
fn test_a_fitting_project_says_nothing() {
    assert!(pwm_codes(
        &pi4(),
        &pwm_map(&[
            (18, 25000, Some((PI4_PWM, 0))),
            (13, 50, Some((PI4_PWM, 1)))
        ])
    )
    .is_empty());
    assert!(pwm_codes(
        &s3(),
        &plain(&[(47, 1000), (48, 1000), (1, 20), (2, 30), (4, 4000)])
    )
    .is_empty());
}

#[test]
fn test_pi4_refusals_name_the_lines() {
    let pi4 = pi4();
    let found = check_map(&pi4, &plain(&[(17, 1000)]));
    assert_eq!(codes(&found), ["PWM_LINE"]);
    assert!(
        found[0].message.contains("GPIO 17 has no hardware PWM")
            && found[0]
                .message
                .contains("GPIO 12, GPIO 13, GPIO 18, GPIO 19")
    );

    let found = check_map(&pi4, &plain(&[(18, 1000), (12, 1000)]));
    assert_eq!(codes(&found), ["PWM_SHARED_CHANNEL"]);
    assert!(found[0]
        .message
        .contains("GPIO 18 and GPIO 12 are the same PWM channel"));

    assert_eq!(
        pwm_codes(&pi4, &plain(&[(18, 30000000)])),
        ["PWM_FREQ_RANGE"]
    );
    // A channel copied from another board, or a stale pick.
    let found = check_map(&pi4, &pwm_map(&[(18, 1000, Some((PI4_PWM, 1)))]));
    assert_eq!(codes(&found), ["PWM_DEVICE"]);
    assert!(found[0].message.contains("pick the pin again"));
}

#[test]
fn test_s3_refusals() {
    let s3 = s3();
    let five = plain(&[(1, 10), (2, 20), (4, 30), (5, 40), (6, 50)]);
    let found = check_map(&s3, &five);
    assert_eq!(codes(&found), ["PWM_FREQUENCIES"]);
    assert!(
        found[0].message.contains("4 different PWM frequencies")
            && found[0].message.contains("uses 5")
    );

    let nine: Vec<(i64, i64)> = [1, 2, 4, 5, 6, 7, 8, 9, 10]
        .iter()
        .map(|line| (*line, 100))
        .collect();
    assert_eq!(pwm_codes(&s3, &plain(&nine)), ["PWM_TOO_MANY"]);

    let found = check_map(&s3, &plain(&[(47, 1)]));
    assert!(codes(&found) == ["PWM_FREQ_RANGE"] && found[0].message.contains("5 to 40000000 Hz"));

    // Above 4882 Hz the duty is rounded: said, not refused.
    let found = check_map(&s3, &plain(&[(47, 25000)]));
    let said: Vec<(&str, bool)> = found
        .iter()
        .map(|finding| (finding.code.as_str(), finding.blocking))
        .collect();
    assert_eq!(said, [("PWM_RESOLUTION", false)]);
}

#[test]
fn test_unknown_and_none() {
    let found = check_map(&pi5(), &plain(&[(18, 1000)]));
    let said: Vec<(&str, bool)> = found
        .iter()
        .map(|finding| (finding.code.as_str(), finding.blocking))
        .collect();
    assert_eq!(said, [("PWM_UNKNOWN", false)]);
    // A firmware that says it has no PWM at all.
    let zephyr = capabilities_of_line(
        "WASMPLC OK caps platform=esp32s3-3pddb buses=gpio,i2c pwm.channels=0",
    );
    let found = check_map(&zephyr, &plain(&[(47, 1000)]));
    assert!(codes(&found) == ["PWM_UNSUPPORTED"] && found[0].message.contains("no hardware PWM"));
}

#[test]
fn test_esp_idf_caps_line_reads_as_the_descriptor_does() {
    let line = "WASMPLC OK caps platform=esp32s3-3pddb buses=gpio,i2c pwm.channels=8 \
                pwm.frequencies=4 pwm.min_hz=5 pwm.max_hz=40000000 pwm.exact_below_hz=4882";
    assert_eq!(capabilities_of_line(line)["pwm"], s3()["pwm"]);
}

#[test]
fn test_artifact_needs_from_wasmplc_io() {
    let io = json!([{"bus": "gpio0", "kind": "gpio", "bus_params": {"chip": "/dev/gpiochip0"},
                     "pwm": [{"line": 18, "offset": 0, "freq_hz": 5, "pwm_device": "fe20c000.pwm",
                              "pwm_channel": 0}]}]);
    assert_eq!(
        pwm_of_io(&io),
        [json!({"line": 18, "freq_hz": 5, "device": "fe20c000.pwm", "channel": 0})]
    );
    assert_eq!(gpio_lines_of_io(&io), [json!(["/dev/gpiochip0", 18])]);
}

fn analog_map(lines: &[i64]) -> Value {
    let channels: Vec<Value> = lines
        .iter()
        .enumerate()
        .map(|(i, line)| {
            json!({"owner": "onboard", "channel": line.to_string(),
                   "label": format!("onboard_{line}"), "direction": "input",
                   "kind": "analog", "at": format!("%IW{}", 2 * i)})
        })
        .collect();
    json!({"version": 0, "buses": [{"name": "onboard", "kind": "gpio", "params": {"chip": "soc"}}],
           "io_modules": [], "channels": channels})
}

#[test]
fn test_analog_tables_and_checks() {
    let (pi4, s3, pi5) = (pi4(), s3(), pi5());
    assert_eq!(
        s3["analog"],
        json!({"lines": [1, 2, 4, 5, 6, 7, 8, 9, 10], "max_mv": 3100})
    );
    assert!(pi4["analog"] == json!({"lines": []}) && pi5["analog"] == json!({"lines": []}));
    assert_eq!(
        project_needs(Some(&analog_map(&[2, 4])))["analog"],
        json!([2, 4])
    );
    // What project_io.parse_io_map returned for analog_map(&[2]).
    let parsed = json!({"buses": {"onboard": {"kind": "gpio", "params": {"chip": "soc"}}},
        "io_modules": {}, "channels": [{"owner": "onboard", "channel": "2", "direction": "input",
        "at": "%IW0", "field_name": "onboard_2", "label": "onboard_2", "symbol_name": "onboard_2",
        "kind": "analog", "pwm": null}]});
    assert_eq!(project_needs(Some(&parsed))["analog"], json!([2]));
    assert!(check_map(&s3, &analog_map(&[2, 4])).is_empty());
    let found = check_map(&s3, &analog_map(&[3, 11]));
    assert!(
        codes(&found) == ["ANALOG_LINE"]
            && found[0]
                .message
                .contains("GPIO 3, GPIO 11 cannot read analog")
    );
    let found = check_map(&pi4, &analog_map(&[4]));
    assert!(
        codes(&found) == ["ANALOG_UNSUPPORTED"] && found[0].message.contains("no analog inputs")
    );
    let found = check_needs(&Map::new(), &object(json!({"analog": [4]})));
    let said: Vec<(&str, bool)> = found
        .iter()
        .map(|finding| (finding.code.as_str(), finding.blocking))
        .collect();
    assert_eq!(said, [("ANALOG_UNKNOWN", false)]);
}

#[test]
fn test_analog_from_a_caps_line_and_from_wasmplc_io() {
    let line =
        "WASMPLC OK caps platform=esp32s3-3pddb analog.lines=1,2,3,4,5,6,7,8,9,10 analog.max_mv=3100";
    assert_eq!(
        capabilities_of_line(line)["analog"],
        json!({"lines": (1..11).collect::<Vec<_>>(), "max_mv": 3100})
    );
    let io = json!([{"bus": "onboard", "kind": "gpio", "bus_params": {"chip": "soc"},
                     "analog": [{"line": 2, "offset": 0}]}]);
    assert_eq!(analog_of_io(&io), [json!(2)]);
    assert_eq!(gpio_lines_of_io(&io), [json!(["soc", 2])]);
}

#[test]
fn test_a_linux_device_says_whether_its_pwm_is_on() {
    let need = project_needs(Some(&pwm_map(&[(18, 1000, Some((PI4_PWM, 0)))])));
    let off = capabilities_of_line(
        "WASMPLC OK caps platform=raspberrypi.rpi4 buses=gpio pwm.controllers= analog.lines=",
    );
    let found = check_needs(&off, &need);
    assert!(
        codes(&found) == ["PWM_NOT_ENABLED"] && found[0].message.contains("dtoverlay=pwm-2chan")
    );
    let on = capabilities_of_line(
        "WASMPLC OK caps platform=raspberrypi.rpi4 buses=gpio pwm.controllers=fe20c000.pwm",
    );
    assert!(check_needs(&on, &need).is_empty());
    // ...and its analog lines, none on a Pi.
    assert_eq!(
        codes(&check_needs(&off, &object(json!({"analog": [4]})))),
        ["ANALOG_UNSUPPORTED"]
    );
}

// ---- test_rgb_io.py (the capability checks) ------------------------------------

#[test]
fn test_the_project_needs_its_rgb_lines() {
    let raw = json!({"buses": [{"name": "onboard", "kind": "gpio", "params": {"chip": "soc"}}],
                     "channels": [{"owner": "onboard", "channel": "38", "label": "onboard_38",
                                   "direction": "output", "kind": "rgb", "at": "%QD4"}]});
    let needs = project_needs(Some(&raw));
    assert_eq!(needs["rgb"], json!([38]));
    assert!(needs["gpio_lines"]
        .as_array()
        .expect("lines")
        .contains(&json!(["soc", 38])));
}

#[test]
fn test_a_module_says_its_rgb_lines() {
    let io = json!([{"kind": "gpio", "bus_params": {"chip": "soc"}, "rgb": [{"line": 38, "offset": 4}]}]);
    assert_eq!(rgb_of_io(&io), [json!(38)]);
    assert!(gpio_lines_of_io(&io).contains(&json!(["soc", 38])));
}

#[test]
fn test_the_descriptor_says_how_many() {
    let desc = object(json!({"buses": [{"kind": "gpio", "lines": [38], "rgb": {"channels": 4}}]}));
    assert_eq!(
        controller_capabilities(&desc)["rgb"],
        json!({"channels": 4})
    );
    let without = object(json!({"buses": [{"kind": "gpio", "lines": [38]}]}));
    assert!(!controller_capabilities(&without).contains_key("rgb"));
}

#[test]
fn test_the_firmwares_caps_line_says_how_many() {
    let line = "WASMPLC OK caps platform=x controller=y runtime=esp-idf rgb.channels=4";
    assert_eq!(capabilities_of_line(line)["rgb"], json!({"channels": 4}));
}

#[test]
fn test_the_check() {
    for (cap, wanted, code) in [
        (Some(json!({"channels": 4})), json!([38]), None),
        (
            Some(json!({"channels": 0})),
            json!([38]),
            Some("RGB_UNSUPPORTED"),
        ),
        (
            Some(json!({"channels": 1})),
            json!([38, 48]),
            Some("RGB_TOO_MANY"),
        ),
        (None, json!([38]), Some("RGB_UNKNOWN")),
    ] {
        let mut target = object(json!({"buses": ["gpio"]}));
        if let Some(cap) = cap {
            target.insert("rgb".to_owned(), cap);
        }
        let needs = object(json!({"buses": ["gpio"], "rgb": wanted}));
        let found: Vec<Finding> = check_needs(&target, &needs)
            .into_iter()
            .filter(|finding| finding.code.starts_with("RGB"))
            .collect();
        assert_eq!(codes(&found), code.into_iter().collect::<Vec<_>>());
        match code {
            Some("RGB_UNKNOWN") => assert!(!found[0].blocking),
            Some(_) => assert!(found[0].blocking),
            None => {}
        }
    }
}
