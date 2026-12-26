//! test_project_io.py: the map's parse, the generated declarations and
//! VAR_EXTERNAL injection, the manifests against given symbols - and, at
//! the end, the tests that build through a real compiler (compiled.symbols
//! / compiled.build), once per installed compiler.

mod support;

use std::path::PathBuf;

use regex::Regex;
use serde_json::{json, Value};
use wasmplc_modkit::gen_layout::Field;
use wasmplc_toolchain::project_io::{
    generate_global_block, generate_io_manifest, generate_monitor_manifest, io_globals,
    parse_io_map, splice_external_blocks, splice_global_block, SpecError, EXTERNAL_MARKER,
};

fn demo_map() -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples/demo_io_map.json");
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path:?}: {e}"))
}

/// `pytest.raises(SpecError, match=pattern)`: the message, searched.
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

fn keys(v: &Value) -> Vec<&str> {
    v.as_object().unwrap().keys().map(String::as_str).collect()
}

#[test]
fn test_pre_rename_devices_key_still_parses() {
    // `devices` is the pre-rename alias for `io_modules`
    // (wasmplc-core/spec/abi.md §5b), accepted on read the same way
    // `protocol` still is for `driver` - an io_map.json written before the
    // rename must keep loading unchanged.
    let legacy = json!({
        "version": 0,
        "buses": [{"name": "i2c1", "kind": "i2c", "params": {"device": "/dev/i2c-1"}}],
        "devices": [{
            "name": "relays", "bus": "i2c1", "descriptor": "raspihats.dq5rly",
            "driver": "i2c-raspihats", "params": {"address": "0x50"}, "refresh_hz": 20,
        }],
        "channels": [],
    });
    let io_map = parse_io_map(&legacy.to_string()).unwrap();
    assert_eq!(keys(&io_map["io_modules"]), ["relays"]);
    assert_eq!(
        io_map["io_modules"]["relays"]["params"],
        json!({"address": "0x50"})
    );
}

#[test]
fn test_io_modules_key_wins_over_the_alias() {
    // Both keys present: the current name is authoritative, so a
    // half-migrated file cannot silently resurrect stale entries.
    let both = json!({
        "version": 0,
        "buses": [{"name": "i2c1", "kind": "i2c", "params": {"device": "/dev/i2c-1"}}],
        "io_modules": [{
            "name": "current", "bus": "i2c1", "descriptor": "raspihats.dq5rly",
            "driver": "i2c-raspihats", "params": {}, "refresh_hz": 20,
        }],
        "devices": [{
            "name": "stale", "bus": "i2c1", "descriptor": "raspihats.dq5rly",
            "driver": "i2c-raspihats", "params": {}, "refresh_hz": 20,
        }],
        "channels": [],
    });
    assert_eq!(
        keys(&parse_io_map(&both.to_string()).unwrap()["io_modules"]),
        ["current"]
    );
}

#[test]
fn test_generated_block_shape() {
    // The spliced ST is (owner, direction)-grouped - the contiguity
    // guarantee is made here, at generation, not hoped for later. Emitted
    // as ONE line so the splice renumbers nothing.
    let io_map = parse_io_map(&demo_map()).unwrap();
    let block = generate_global_block(&io_map);
    assert!(!block.contains('\n')); // single line - the splice must not add lines
    assert_eq!(
        block,
        "VAR_GLOBAL \
         pcf8574_20_pin3 AT %IX1.3 : BOOL; \
         pcf8574_20_pin4 AT %QX0.4 : BOOL; \
         gpio0_5 AT %IX0.5 : BOOL; \
         END_VAR"
    );

    let spliced = splice_global_block(
        "PROGRAM main\nVAR x : BOOL; END_VAR\n;\nEND_PROGRAM\n\nCONFIGURATION Config0\n\
         \x20   RESOURCE Res0 ON PLC\n    END_RESOURCE\nEND_CONFIGURATION\n",
        &io_map,
    )
    .unwrap();
    // Inserted inline on the CONFIGURATION line (a space, no newline),
    // before RESOURCE - so no line below the CONFIGURATION shifts down.
    assert!(spliced.contains("CONFIGURATION Config0 VAR_GLOBAL "));
    assert!(spliced.find("VAR_GLOBAL").unwrap() < spliced.find("RESOURCE").unwrap());
}

#[test]
fn test_splice_requires_a_configuration() {
    let io_map = parse_io_map(&demo_map()).unwrap();
    assert_raises(
        splice_global_block(
            "PROGRAM main\nVAR x : BOOL; END_VAR\n;\nEND_PROGRAM\n",
            &io_map,
        ),
        "no `CONFIGURATION",
    );
}

#[test]
fn test_empty_map_is_valid_and_inert() {
    let io_map = parse_io_map(r#"{"version": 0}"#).unwrap();
    assert_eq!(io_map["channels"], json!([]));
    assert_eq!(generate_global_block(&io_map), "");
    assert_eq!(
        splice_global_block("anything", &io_map).unwrap(),
        "anything"
    );
    assert_eq!(
        generate_io_manifest(&io_map, &[]).unwrap(),
        Vec::<Value>::new()
    );
}

#[test]
fn test_monitor_manifest_watches_a_device_with_no_channels_yet() {
    // The commissioning case that motivates the whole feature: a device
    // has just been added and has no channels mapped. generate_io_manifest
    // is keyed off channels and correctly emits nothing - but "is that
    // board actually on the bus?" is exactly the question the user has at
    // that moment, so the MONITOR manifest is keyed off devices and emits
    // it.
    let io_map = parse_io_map(
        &json!({
            "version": 0,
            "buses": [{"name": "i2c1", "kind": "i2c", "params": {"device": "/dev/i2c-1"}}],
            "io_modules": [{
                "name": "relays", "bus": "i2c1", "descriptor": "raspihats.dq5rly",
                "driver": "i2c-raspihats", "refresh_hz": 20, "params": {"address": "0x50"},
            }],
        })
        .to_string(),
    )
    .unwrap();
    assert_eq!(
        generate_io_manifest(&io_map, &[]).unwrap(),
        Vec::<Value>::new()
    );

    let entries = generate_monitor_manifest(&io_map);
    assert_eq!(
        entries,
        vec![json!({
            "bus": "i2c1", "kind": "i2c", "bus_params": {"device": "/dev/i2c-1"},
            "io_module": "relays", "descriptor": "raspihats.dq5rly",
            "driver": "i2c-raspihats", "io_module_params": {"address": "0x50"},
            "refresh_hz": 20,
        })]
    );
    // No runs: there is no compiled program, so no process image to place
    // channels in - which is what lets this be derived from io_map.json
    // alone, before any build has ever run.
    assert!(entries[0].get("inputs").is_none() && entries[0].get("outputs").is_none());
}

#[test]
fn test_monitor_manifest_excludes_gpio() {
    // Presence on a gpio bus would mean claiming lines, and requesting an
    // output line DRIVES it - the write the monitor must not do.
    let io_map = parse_io_map(
        &json!({
            "version": 0,
            "buses": [
                {"name": "gpio0", "kind": "gpio", "params": {"chip": "/dev/gpiochip0"}},
                {"name": "i2c1", "kind": "i2c", "params": {"device": "/dev/i2c-1"}},
            ],
            "io_modules": [{
                "name": "relays", "bus": "i2c1", "descriptor": "raspihats.dq5rly",
                "driver": "i2c-raspihats", "refresh_hz": 20, "params": {"address": "0x50"},
            }],
            "channels": [{"owner": "gpio0", "channel": "line3", "label": "gpio0_line3", "direction": "input", "at": "%IX0.0"}],
        })
        .to_string(),
    )
    .unwrap();
    let modules: Vec<Value> = generate_monitor_manifest(&io_map)
        .iter()
        .map(|e| e["io_module"].clone())
        .collect();
    assert_eq!(modules, vec![json!("relays")]);
}

#[test]
fn test_legacy_versioned_descriptor_ref_is_stripped() {
    // Descriptors are unversioned (2026-08-11); an io_map.json written
    // before that pins `id@version`. Accepted forever, emitted as the bare
    // id, so nothing downstream ever sees the dead version suffix.
    let io_map = parse_io_map(
        &json!({
            "version": 0,
            "buses": [{"name": "i2c1", "kind": "i2c", "params": {"device": "/dev/i2c-1"}}],
            "io_modules": [{
                "name": "relays", "bus": "i2c1", "descriptor": "raspihats.dq5rly@1",
                "driver": "i2c-raspihats", "refresh_hz": 20, "params": {"address": "0x50"},
            }],
        })
        .to_string(),
    )
    .unwrap();
    assert_eq!(
        generate_monitor_manifest(&io_map)[0]["descriptor"],
        "raspihats.dq5rly"
    );
}

#[test]
fn test_monitor_manifest_empty_map_is_inert() {
    assert!(generate_monitor_manifest(&parse_io_map(r#"{"version": 0}"#).unwrap()).is_empty());
}

#[test]
fn test_parse_errors() {
    let cases: &[(&str, &str)] = &[
        ("not json {", "not valid JSON"),
        (r#"{"version": 1}"#, "unsupported version"),
        (
            r#"{"version": 0, "buses": [{"name": "b0", "kind": "spi"}]}"#,
            "unknown kind",
        ),
        (
            r#"{"version": 0, "buses": [{"name": "b0", "kind": "i2c"}, {"name": "b0", "kind": "i2c"}]}"#,
            "declared more than once",
        ),
        (
            r#"{"version": 0, "io_modules": [{"name": "d0", "bus": "nope", "descriptor": "x@1", "protocol": "i2c-raw-byte", "refresh_hz": 10}]}"#,
            "undeclared bus",
        ),
        (
            r#"{"version": 0, "buses": [{"name": "g0", "kind": "gpio"}], "io_modules": [{"name": "d0", "bus": "g0", "descriptor": "x@1", "protocol": "i2c-raw-byte", "refresh_hz": 10}]}"#,
            "gpio buses take channels directly",
        ),
        (
            r#"{"version": 0, "channels": [{"owner": "ghost", "channel": "pin0", "direction": "input", "at": "%IX0.0"}]}"#,
            "neither a declared I/O module nor a gpio bus",
        ),
        (
            r#"{"version": 0, "buses": [{"name": "i2c0", "kind": "i2c"}], "channels": [{"owner": "i2c0", "channel": "5", "direction": "input", "at": "%IX0.0"}]}"#,
            "only gpio channels may attach directly to a bus",
        ),
        (
            r#"{"version": 0, "buses": [{"name": "g0", "kind": "gpio"}], "channels": [{"owner": "g0", "channel": "5", "label": "g0_5", "direction": "input", "at": "%QX0.0"}]}"#,
            "doesn't match location",
        ),
        (
            r#"{"version": 0, "buses": [{"name": "g0", "kind": "gpio"}], "channels": [{"owner": "g0", "channel": "5", "label": "g0_5", "direction": "input", "at": "%IW1"}]}"#,
            "must be a %IX/%QX location",
        ),
        (
            r#"{"version": 0, "buses": [{"name": "g0", "kind": "gpio"}], "channels": [{"owner": "g0", "channel": "5", "label": "g0_5", "direction": "input", "at": "%IX0.0"},{"owner": "g0", "channel": "5", "label": "g0_5", "direction": "input", "at": "%IX0.1"}]}"#,
            "declared more than once",
        ),
        (
            r#"{"version": 0, "buses": [{"name": "g0", "kind": "gpio"}], "channels": [{"owner": "g0", "channel": "5", "label": "g0_5", "direction": "input", "at": "%IX0.0"},{"owner": "g0", "channel": "6", "label": "g0_6", "direction": "input", "at": "%IX0.0"}]}"#,
            "bound more than once",
        ),
        (
            r#"{"version": 0, "buses": [{"name": "g0", "kind": "gpio"}], "channels": [{"owner": "g0", "channel": "line", "label": "g0_line", "direction": "input", "at": "%IX0.0"}]}"#,
            "no trailing digit",
        ),
        (
            // a label with a leading digit isn't a valid IEC identifier
            r#"{"version": 0, "buses": [{"name": "g0", "kind": "gpio"}], "channels": [{"owner": "g0", "channel": "5", "direction": "input", "at": "%IX0.0", "label": "24V_ok"}]}"#,
            "not a valid IEC identifier",
        ),
        (
            // a label colliding with another channel's generated name
            r#"{"version": 0, "buses": [{"name": "g0", "kind": "gpio"}], "channels": [{"owner": "g0", "channel": "5", "direction": "input", "at": "%IX0.5", "label": "g0_6"},{"owner": "g0", "channel": "6", "label": "g0_6", "direction": "input", "at": "%IX0.6"}]}"#,
            "collides with the symbol",
        ),
        (
            // two labels equal case-insensitively (IEC is case-insensitive)
            r#"{"version": 0, "buses": [{"name": "g0", "kind": "gpio"}], "channels": [{"owner": "g0", "channel": "5", "direction": "input", "at": "%IX0.5", "label": "Start"},{"owner": "g0", "channel": "6", "direction": "input", "at": "%IX0.6", "label": "START"}]}"#,
            "collides with the symbol",
        ),
    ];
    for (payload, pattern) in cases {
        assert_raises(parse_io_map(payload), pattern);
    }
}

#[test]
fn test_a_label_is_the_global_and_nothing_rides_along() {
    // A labeled channel: the label IS the located global (matiec forbids
    // two globals at one address), with no generated name beside it - it
    // served nothing (florin, 2026-12-07). An I/O module's pin with no
    // label is still its generated `{module}_{pin}`.
    let io_map = parse_io_map(
        r#"{"version": 0, "buses": [{"name": "gpio0", "kind": "gpio"}, {"name": "i2c0", "kind": "i2c"}], "io_modules": [{"name": "pcf", "bus": "i2c0", "descriptor": "nxp.pcf8574", "driver": "i2c-pcf8574", "params": {}, "refresh_hz": 20}], "channels": [{"owner": "gpio0", "channel": "5", "direction": "input", "at": "%IX0.5", "label": "START_BUTTON"},{"owner": "pcf", "channel": "pin3", "direction": "input", "at": "%IX1.3"}]}"#,
    )
    .unwrap();
    assert_eq!(
        generate_global_block(&io_map),
        "VAR_GLOBAL START_BUTTON AT %IX0.5 : BOOL; pcf_pin3 AT %IX1.3 : BOOL; END_VAR"
    );
}

#[test]
fn test_a_gpio_mapping_without_a_tag_is_refused() {
    // Every GPIO mapping has a tag (florin, 2026-12-07: "There is no
    // mapping without a tag"); no `gpio0_5` is made up for one.
    for label in [None, Some("")] {
        let mut channel =
            json!({"owner": "gpio0", "channel": "5", "direction": "input", "at": "%IX0.5"});
        if let Some(label) = label {
            channel["label"] = json!(label);
        }
        let map = json!({"version": 0, "buses": [{"name": "gpio0", "kind": "gpio"}], "channels": [channel]});
        assert_raises(parse_io_map(&map.to_string()), "a GPIO mapping needs a tag");
    }
}

#[test]
fn test_channel_bit_must_equal_physical_index() {
    // A channel's compiled bit must equal its physical index (line/pin
    // from the name) within a byte-aligned block. A channel landing
    // anywhere else - here `gpio5` (physical line 5) compiled at bit 0 -
    // is a layout inconsistency the manifest generator must refuse.
    let io_map = parse_io_map(
        r#"{"version": 0, "buses": [{"name": "g0", "kind": "gpio"}], "channels": [{"owner": "g0", "channel": "5", "label": "g0_5", "direction": "input", "at": "%IX0.0"}]}"#,
    )
    .unwrap();
    let syms = symbols(json!([
        {"path": "CONFIG0.G0_5", "type": "BOOL", "offset": 0, "size": 1, "bit": 0, "flags": []},
    ]));
    assert_raises(generate_io_manifest(&io_map, &syms), "physical index 5");
}

#[test]
fn test_channels_must_share_one_byte_aligned_block() {
    // Two channels of one owner/direction whose bases disagree are
    // rejected - line 1 at bit 1 (base byte 0) but line 2 at bit 18 (base
    // byte 2) can't be one line_indexed run.
    let io_map = parse_io_map(
        r#"{"version": 0, "buses": [{"name": "g0", "kind": "gpio"}], "channels": [{"owner": "g0", "channel": "1", "label": "g0_1", "direction": "input", "at": "%IX0.1"},{"owner": "g0", "channel": "2", "label": "g0_2", "direction": "input", "at": "%IX2.2"}]}"#,
    )
    .unwrap();
    let syms = symbols(json!([
        {"path": "CONFIG0.G0_1", "type": "BOOL", "offset": 0, "size": 1, "bit": 1, "flags": []},
        {"path": "CONFIG0.G0_2", "type": "BOOL", "offset": 2, "size": 1, "bit": 2, "flags": []},
    ]));
    assert_raises(generate_io_manifest(&io_map, &syms), "byte-aligned block");
}

#[test]
fn test_channel_without_bit_index_rejected() {
    // A wasmplc-0-shaped symbol (no bit) reaching manifest generation is a
    // toolchain inconsistency.
    let io_map = parse_io_map(
        r#"{"version": 0, "buses": [{"name": "g0", "kind": "gpio"}], "channels": [{"owner": "g0", "channel": "1", "label": "g0_1", "direction": "input", "at": "%IX0.0"}]}"#,
    )
    .unwrap();
    let syms = symbols(
        json!([{"path": "CONFIG0.G0_1", "type": "BOOL", "offset": 0, "size": 1, "flags": []}]),
    );
    assert_raises(generate_io_manifest(&io_map, &syms), "without a bit index");
}

// -- splice_external_blocks: auto-injected VAR_EXTERNAL (spec/io-tags.md) --

fn tag_map() -> Value {
    parse_io_map(
        r#"{"version": 0, "buses": [{"name": "gpio0", "kind": "gpio", "params": {"chip": "/dev/gpiochip0"}}], "channels": [{"owner": "gpio0", "channel": "5", "direction": "input", "at": "%IX0.5", "label": "START_BUTTON"}]}"#,
    )
    .unwrap()
}

/// The injected block is a VAR_EXTERNAL declaring `name : BOOL;` - its
/// marker comment distinguishes it from a hand-written one.
fn has_injected_external(text: &str, name: &str) -> bool {
    text.contains(EXTERNAL_MARKER) && text.contains(&format!("{name} : BOOL;"))
}

#[test]
fn test_external_injected_into_program_referencing_a_tag() {
    let src = "PROGRAM main\n  VAR y : BOOL; END_VAR\n  y := START_BUTTON;\nEND_PROGRAM\n";
    let out = splice_external_blocks(src, &io_globals(&tag_map())).unwrap();
    assert!(has_injected_external(&out, "START_BUTTON"));
    // Injected before the existing VAR block, after the header.
    assert!(out.find("VAR_EXTERNAL").unwrap() < out.find("VAR y").unwrap());
}

#[test]
fn test_external_not_injected_when_already_declared() {
    // A hand-written VAR_EXTERNAL for the same tag: no second declaration.
    let src = "PROGRAM main\n  VAR_EXTERNAL START_BUTTON : BOOL; END_VAR\n  y := START_BUTTON;\nEND_PROGRAM\n";
    let out = splice_external_blocks(src, &io_globals(&tag_map())).unwrap();
    assert!(!out.contains(EXTERNAL_MARKER));
    assert_eq!(out, src);
}

#[test]
fn test_external_not_injected_when_a_local_shadows() {
    let src =
        "PROGRAM main\n  VAR START_BUTTON : BOOL; END_VAR\n  START_BUTTON := TRUE;\nEND_PROGRAM\n";
    let out = splice_external_blocks(src, &io_globals(&tag_map())).unwrap();
    assert!(!out.contains(EXTERNAL_MARKER)); // the local var wins, no injection
}

#[test]
fn test_external_ignores_comments_strings_and_substrings() {
    let src = "PROGRAM main\n  VAR msg : STRING; y : BOOL; startup : BOOL; END_VAR\n\
               \x20 (* START_BUTTON in a comment *)\n\
               \x20 msg := 'press START_BUTTON now';\n\
               \x20 y := startup;  // START_BUTTON mentioned here too\n\
               \x20 y := my_START_BUTTON_x;\n\
               END_PROGRAM\n";
    let out = splice_external_blocks(src, &io_globals(&tag_map())).unwrap();
    assert!(!out.contains(EXTERNAL_MARKER)); // none of those are a real reference
}

#[test]
fn test_external_referenced_in_function_is_an_error() {
    let src = "FUNCTION f : BOOL\n  f := START_BUTTON;\nEND_FUNCTION\n\
               PROGRAM main\n  VAR y : BOOL; END_VAR\n  y := f();\nEND_PROGRAM\n";
    assert_raises(
        splice_external_blocks(src, &io_globals(&tag_map())),
        "referenced in FUNCTION 'f'",
    );
}

#[test]
fn test_external_noop_without_channels() {
    let empty = parse_io_map(r#"{"version": 0}"#).unwrap();
    let src = "PROGRAM main\n  y := START_BUTTON;\nEND_PROGRAM\n";
    assert_eq!(
        splice_external_blocks(src, &io_globals(&empty)).unwrap(),
        src
    );
}

// -- line-number preservation: the splices must not renumber user source --
// (both blocks go inline on the header/CONFIGURATION line, adding no
// lines), so the compiler's error line numbers point at the user's code.

#[test]
fn test_splice_preserves_user_line_numbers() {
    // Neither splice may push a user line to a new line number: every line
    // of the original source must appear at the same 1-based index in the
    // spliced output.
    let source = "PROGRAM main\n\
                  \x20 VAR y : BOOL; END_VAR\n\
                  \x20 y := START_BUTTON;\n\
                  \x20 y := NOT y;\n\
                  END_PROGRAM\n\
                  \n\
                  CONFIGURATION Config0\n\
                  \x20   RESOURCE Res0 ON PLC\n\
                  \x20   END_RESOURCE\n\
                  END_CONFIGURATION\n";
    let map = tag_map();
    let spliced = splice_external_blocks(
        &splice_global_block(source, &map).unwrap(),
        &io_globals(&map),
    )
    .unwrap();
    let orig: Vec<&str> = source.lines().collect();
    let out: Vec<&str> = spliced.lines().collect();
    assert_eq!(out.len(), orig.len()); // no lines added
    for (i, line) in orig.iter().enumerate() {
        // The two host lines are prefixes of their (now longer) spliced
        // lines; every other line is untouched.
        if i == 0 || i == 6 {
            assert!(out[i].starts_with(line));
        } else {
            assert_eq!(out[i], *line, "line {} moved/changed", i + 1);
        }
    }
}

// --- when an I/O module stops answering (wasmplc/spec/io-loss.md) -----------

fn hat_map(module_extra: &str, channels_extra: &str) -> String {
    format!(
        r#"{{"version": 0, "buses": [{{"name": "i2c0", "kind": "i2c"}}], "io_modules": [{{"name": "hat_60", "bus": "i2c0", "descriptor": "raspihats.di6acdq6rly", "driver": "i2c-raspihats", "params": {{"address": "0x60"}}, "refresh_hz": 20{module_extra}}}], "channels": [{{"owner": "hat_60", "channel": "di0", "direction": "input", "at": "%IX2.0"}}{channels_extra}]}}"#
    )
}

fn hat_symbols() -> Vec<Field> {
    symbols(json!([
        {"path": "CONFIG0.HAT_60_DI0", "type": "BOOL", "offset": 2, "size": 1, "bit": 0, "flags": []},
        {"path": "CONFIG0.HAT_60_COMM_OK", "type": "BOOL", "offset": 4, "size": 1, "bit": 3, "flags": []},
    ]))
}

const COMM_OK: &str = r#", {"owner": "hat_60", "channel": "comm_ok", "kind": "health", "direction": "input", "at": "%IX4.3"}"#;

#[test]
fn test_comm_ok_is_the_modules_health_run_beside_its_settings() {
    let io_map = parse_io_map(&hat_map(
        r#", "clear_invalid_inputs": true, "fault_on_loss": true"#,
        COMM_OK,
    ))
    .unwrap();
    let entries = generate_io_manifest(&io_map, &hat_symbols()).unwrap();
    let [entry] = entries.as_slice() else {
        panic!("one entry: {entries:?}")
    };
    assert_eq!(
        entry["health"],
        json!({"base_offset": 4, "base_bit": 3, "count": 1, "size": 1})
    );
    assert_eq!(entry["clear_invalid_inputs"], json!(true));
    assert_eq!(entry["fault_on_loss"], json!(true));
    assert_eq!(entry["inputs"]["bits"], json!([0]));
    // The program codes against it like any tag.
    assert!(generate_global_block(&io_map)
        .to_uppercase()
        .contains("HAT_60_COMM_OK AT %IX4.3 : BOOL;"));
}

#[test]
fn test_a_map_without_them_emits_what_it_always_did() {
    let io_map = parse_io_map(&hat_map("", "")).unwrap();
    let entries = generate_io_manifest(&io_map, &hat_symbols()[..1]).unwrap();
    assert_eq!(entries.len(), 1);
    for key in ["health", "clear_invalid_inputs", "fault_on_loss"] {
        assert!(entries[0].get(key).is_none());
    }
    // Off is not said either.
    let io_map = parse_io_map(&hat_map(
        r#", "clear_invalid_inputs": false, "fault_on_loss": false"#,
        "",
    ))
    .unwrap();
    let entries = generate_io_manifest(&io_map, &hat_symbols()[..1]).unwrap();
    assert_eq!(entries.len(), 1);
    for key in ["clear_invalid_inputs", "fault_on_loss"] {
        assert!(entries[0].get(key).is_none());
    }
}

#[test]
fn test_a_module_with_only_comm_ok_still_gets_its_entry() {
    let map = hat_map(r#", "fault_on_loss": true"#, "").replace(
        r#"{"owner": "hat_60", "channel": "di0", "direction": "input", "at": "%IX2.0"}"#,
        &COMM_OK[2..],
    );
    let io_map = parse_io_map(&map).unwrap();
    let entries = generate_io_manifest(&io_map, &hat_symbols()[1..]).unwrap();
    let [entry] = entries.as_slice() else {
        panic!("one entry: {entries:?}")
    };
    assert_eq!(entry["io_module"], "hat_60");
    assert_eq!(entry["fault_on_loss"], json!(true));
    assert!(entry.get("inputs").is_none());
    assert_eq!(entry["health"]["base_bit"], 3);
}

#[test]
fn test_bad_health_settings_are_refused() {
    let wrong_place = COMM_OK.replace("%IX4.3", "%IX2.0");
    let cases: [(&str, &str, &str); 4] = [
        (
            r#", "fault_on_loss": "yes""#,
            "",
            "fault_on_loss must be true or false",
        ),
        (
            "",
            r#", {"owner": "hat_60", "channel": "ok", "kind": "health", "direction": "input", "at": "%IX4.3"}"#,
            "named comm_ok",
        ),
        (
            "",
            r#", {"owner": "hat_60", "channel": "comm_ok", "kind": "health", "direction": "output", "at": "%QX4.3"}"#,
            "comm_ok is an input",
        ),
        ("", &wrong_place, "bound more than once"),
    ];
    for (module_extra, channels_extra, pattern) in cases {
        assert_raises(
            parse_io_map(&hat_map(module_extra, channels_extra)),
            pattern,
        );
    }
}

#[test]
fn test_a_gpio_bus_has_no_health_channel() {
    assert_raises(
        parse_io_map(
            r#"{"version": 0, "buses": [{"name": "g0", "kind": "gpio"}], "channels": [{"owner": "g0", "channel": "comm_ok", "kind": "health", "direction": "input", "at": "%IX0.0"}]}"#,
        ),
        "belongs to an I/O module",
    );
}

// ---- through a real compiler (compiled.symbols / compiled.build) ----------

fn compiled_symbols(compiler: &support::Compiler, source_text: &str) -> Vec<Field> {
    support::compiled_symbol_fields(compiler, source_text)
}

fn symbol_paths(symbols: &[Field]) -> Vec<String> {
    symbols
        .iter()
        .map(|s| s["path"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn test_demo_io_fixture_resolves_contiguous_offsets() {
    // wasmplc-toolchain/wasmplc-build/examples/demo_io.st + demo_io_map.json: one i2c-raw-byte
    // device (input + output channel) and one gpio bus (input channel),
    // spliced then cross-checked against the offsets a real compiler gave.
    support::for_each_compiler(&[], |compiler| {
        let io_map = parse_io_map(&demo_map()).unwrap();
        let demo_io = support::toolchain_dir().join("examples/demo_io.st");
        let source_text =
            splice_global_block(&std::fs::read_to_string(demo_io).unwrap(), &io_map).unwrap();
        let pi_symbols = compiled_symbols(compiler, &source_text);
        let io = generate_io_manifest(&io_map, &pi_symbols).unwrap();

        let by_bus: std::collections::BTreeMap<&str, &Value> =
            io.iter().map(|e| (e["bus"].as_str().unwrap(), e)).collect();
        assert_eq!(
            by_bus.keys().copied().collect::<Vec<_>>(),
            ["gpio0", "i2c0"],
            "[{}]",
            compiler.name
        );

        let i2c = by_bus["i2c0"];
        assert_eq!(i2c["kind"], "i2c");
        assert_eq!(i2c["bus_params"], json!({"device": "/dev/i2c-1"}));
        assert_eq!(i2c["io_module"], "pcf8574_20");
        assert_eq!(i2c["descriptor"], "nxp.pcf8574");
        assert_eq!(i2c["driver"], "i2c-raw-byte");
        assert_eq!(i2c["io_module_params"], json!({"address": "0x20"}));
        assert_eq!(i2c["refresh_hz"], 50);
        assert_eq!(i2c["inputs"]["count"], 1);
        assert_eq!(i2c["inputs"]["bits"], json!([3]));
        assert_eq!(i2c["outputs"]["count"], 1);
        assert_eq!(i2c["outputs"]["bits"], json!([4]));

        let gpio = by_bus["gpio0"];
        assert_eq!(gpio["kind"], "gpio");
        assert_eq!(gpio["bus_params"], json!({"chip": "/dev/gpiochip0"}));
        assert_eq!(gpio["inputs"]["lines"], json!([5]));
        // gpio channels attach directly to the bus
        assert!(gpio.get("io_module").is_none());

        // The io-map's offsets must be the SAME offsets wasmplc.symbols
        // reports for the same located variables, not a second description
        // of the memory layout that could silently drift out of sync.
        // Spliced globals live at CONFIGURATION scope: <NAME>, from the
        // resource on.
        let offset_of = |path: &str| {
            pi_symbols
                .iter()
                .find(|s| s["path"] == path)
                .unwrap_or_else(|| panic!("[{}] no symbol {path}", compiler.name))["offset"]
                .clone()
        };
        assert_eq!(i2c["inputs"]["base_offset"], offset_of("PCF8574_20_PIN3"));
        assert_eq!(i2c["outputs"]["base_offset"], offset_of("PCF8574_20_PIN4"));
        assert_eq!(gpio["inputs"]["base_offset"], offset_of("GPIO0_5"));
    });
}

#[test]
fn test_labeled_channel_compiles_and_resolves() {
    // End-to-end through a real compiler: a program references the label
    // (not the generated name), the located global resolves, and the
    // manifest places the channel at its physical bit via the label.
    support::for_each_compiler(&[], |compiler| {
        let io_map = parse_io_map(
            r#"{"version": 0, "buses": [{"name": "gpio0", "kind": "gpio"}], "channels": [{"owner": "gpio0", "channel": "5", "direction": "input", "at": "%IX0.5", "label": "START_BUTTON"}]}"#,
        )
        .unwrap();
        let source = "PROGRAM main\n\
                      \x20 VAR_EXTERNAL START_BUTTON : BOOL; END_VAR\n\
                      \x20 VAR y : BOOL; END_VAR\n\
                      \x20 y := START_BUTTON;\n\
                      END_PROGRAM\n\n\
                      CONFIGURATION Config0\n\
                      \x20   RESOURCE Res0 ON PLC\n\
                      \x20       TASK t(INTERVAL := T#100ms, PRIORITY := 0);\n\
                      \x20       PROGRAM p0 WITH t : main;\n\
                      \x20   END_RESOURCE\n\
                      END_CONFIGURATION\n";
        let pi_symbols = compiled_symbols(compiler, &splice_global_block(source, &io_map).unwrap());
        let paths = symbol_paths(&pi_symbols);
        // The label is the symbol; the generated name is NOT a compiled global.
        assert!(
            paths.iter().any(|p| p == "START_BUTTON"),
            "[{}] {paths:?}",
            compiler.name
        );
        assert!(
            !paths.iter().any(|p| p == "GPIO0_5"),
            "[{}] {paths:?}",
            compiler.name
        );
        // The manifest resolves the channel via the label and places it at bit 5.
        let gpio = generate_io_manifest(&io_map, &pi_symbols).unwrap()[0].clone();
        assert_eq!(gpio["inputs"]["lines"], json!([5]), "[{}]", compiler.name);
    });
}

#[test]
fn test_tag_compiles_without_user_var_external() {
    // The whole point, end-to-end: user code references the tag with NO
    // VAR_EXTERNAL of its own; after both splices, a real compiler
    // compiles it and the tag resolves to the channel's address.
    support::for_each_compiler(&[], |compiler| {
        let source = "PROGRAM main\n\
                      \x20 VAR y : BOOL; END_VAR\n\
                      \x20 y := START_BUTTON;\n\
                      END_PROGRAM\n\n\
                      CONFIGURATION Config0\n\
                      \x20   RESOURCE Res0 ON PLC\n\
                      \x20       TASK t(INTERVAL := T#100ms, PRIORITY := 0);\n\
                      \x20       PROGRAM p0 WITH t : main;\n\
                      \x20   END_RESOURCE\n\
                      END_CONFIGURATION\n";
        let map = tag_map();
        let spliced = splice_external_blocks(
            &splice_global_block(source, &map).unwrap(),
            &io_globals(&map),
        )
        .unwrap();
        assert!(spliced.contains("VAR_EXTERNAL")); // injected, since the user wrote none
        let paths = symbol_paths(&compiled_symbols(compiler, &spliced));
        assert!(
            paths.iter().any(|p| p == "START_BUTTON"),
            "[{}] {paths:?}",
            compiler.name
        );
    });
}

#[test]
fn test_tag_compiles_in_function_block_without_user_var_external() {
    // VAR_EXTERNAL is legal in a FUNCTION_BLOCK (unlike FUNCTION); the
    // auto-injection compiles there too.
    support::for_each_compiler(&[], |compiler| {
        let source = "FUNCTION_BLOCK fb\n\
                      \x20 VAR q : BOOL; END_VAR\n\
                      \x20 q := START_BUTTON;\n\
                      END_FUNCTION_BLOCK\n\n\
                      PROGRAM main\n\
                      \x20 VAR inst : fb; END_VAR\n\
                      \x20 inst();\n\
                      END_PROGRAM\n\n\
                      CONFIGURATION Config0\n\
                      \x20   RESOURCE Res0 ON PLC\n\
                      \x20       TASK t(INTERVAL := T#100ms, PRIORITY := 0);\n\
                      \x20       PROGRAM p0 WITH t : main;\n\
                      \x20   END_RESOURCE\n\
                      END_CONFIGURATION\n";
        let map = tag_map();
        let spliced = splice_external_blocks(
            &splice_global_block(source, &map).unwrap(),
            &io_globals(&map),
        )
        .unwrap();
        let paths = symbol_paths(&compiled_symbols(compiler, &spliced));
        assert!(
            paths.iter().any(|p| p == "START_BUTTON"),
            "[{}] {paths:?}",
            compiler.name
        );
    });
}

#[test]
fn test_an_error_line_is_the_users_line() {
    // The whole point of the inline splice, end-to-end: a syntax error on
    // the user's line N is reported as line N, not N + (spliced lines).
    // Before the inline-splice fix it came back shifted by the 4-line
    // VAR_EXTERNAL block.
    support::for_each_compiler(&[], |compiler| {
        let source = "PROGRAM main\n\
                      \x20 VAR y : BOOL; END_VAR\n\
                      \x20 y := START_BUTTON;\n\
                      \x20 y := AND TRUE;\n\
                      END_PROGRAM\n\
                      \n\
                      CONFIGURATION Config0\n\
                      \x20   RESOURCE Res0 ON PLC\n\
                      \x20       TASK t(INTERVAL := T#100ms, PRIORITY := 0);\n\
                      \x20       PROGRAM p0 WITH t : main;\n\
                      \x20   END_RESOURCE\n\
                      END_CONFIGURATION\n";
        // line 4, `y := AND TRUE;`, is the deliberate syntax error
        let map = tag_map();
        let spliced = splice_external_blocks(
            &splice_global_block(source, &map).unwrap(),
            &io_globals(&map),
        )
        .unwrap();
        let workdir = tempfile::tempdir().unwrap();
        let result = support::build(compiler, workdir.path(), &spliced, &[]);
        let said = support::said(&result);
        assert!(!result.status.success(), "[{}] {said}", compiler.name);
        // Every compiler's error is said `<file>:<line>:`; the line is the user's 4.
        assert!(said.contains("project.st:4:"), "[{}] {said}", compiler.name);
    });
}
