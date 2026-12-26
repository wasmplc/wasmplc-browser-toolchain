//! eds_import: a CANopen EDS (CiA306 INI) becomes a wasmplc/v0 io-module
//! with driver=canopen (test_eds_import.py). A compact synthetic EDS with
//! one RxPDO (output) and one TxPDO (input) mapping, plus a padding entry
//! that must be dropped, checked against the generated descriptor - parsed
//! back as the engineering server reads a catalog file
//! (server/src/yamlfile.rs): YAML 1.2's core schema, no key twice, no
//! anchor, alias or tag.

use std::collections::HashSet;

use serde_json::{json, Map, Value};
use wasmplc_toolchain::eds_import::to_descriptor;
use yaml_rust2::parser::{Event, MarkedEventReceiver, Parser};
use yaml_rust2::scanner::Marker;
use yaml_rust2::{Yaml, YamlLoader};

/// Every event of a YAML text, to see what the server's reader refuses.
#[derive(Default)]
struct Events(Vec<Event>);

impl MarkedEventReceiver for Events {
    fn on_event(&mut self, event: Event, _mark: Marker) {
        self.0.push(event);
    }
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
                object.insert(
                    key.as_str().expect("a key that is text").to_owned(),
                    as_json(member),
                );
            }
            Value::Object(object)
        }
        Yaml::Null => Value::Null,
        other => panic!("not plain YAML: {other:?}"),
    }
}

/// What the server refuses outright: an anchor, an alias, a tag, a key
/// twice. Then the text, read.
fn load(text: &str) -> Value {
    let mut events = Events::default();
    Parser::new_from_str(text)
        .load(&mut events, false)
        .expect("YAML");
    // One set of keys for each mapping open, the innermost last; a key is
    // every other scalar of a mapping.
    let mut mappings: Vec<(HashSet<String>, bool)> = Vec::new();
    let key_of_entry = |value: Option<&str>, mappings: &mut Vec<(HashSet<String>, bool)>| {
        if let Some((keys, is_key_next)) = mappings.last_mut() {
            if *is_key_next {
                if let Some(key) = value {
                    assert!(keys.insert(key.to_owned()), "the key {key:?} twice");
                }
            }
            *is_key_next = !*is_key_next;
        }
    };
    for event in &events.0 {
        match event {
            Event::Alias(_) => panic!("an alias: the server's reader refuses it"),
            Event::Scalar(value, _, anchor, tag) => {
                assert!(
                    *anchor == 0 && tag.is_none(),
                    "an anchor or tag: the server's reader refuses it"
                );
                key_of_entry(Some(value), &mut mappings);
            }
            Event::SequenceStart(anchor, tag) | Event::MappingStart(anchor, tag) => {
                assert!(
                    *anchor == 0 && tag.is_none(),
                    "an anchor or tag: the server's reader refuses it"
                );
                key_of_entry(None, &mut mappings);
                if matches!(event, Event::MappingStart(..)) {
                    mappings.push((HashSet::new(), true));
                } else {
                    mappings.push((HashSet::new(), false));
                }
            }
            Event::SequenceEnd | Event::MappingEnd => {
                mappings.pop();
            }
            _ => {}
        }
    }
    as_json(&YamlLoader::load_from_str(text).expect("YAML")[0])
}

// Minimal but realistic: identity, one RPDO map (0x1600) with one real
// object (0x6200/01, 8 bits) plus an 8-bit padding entry (index 0 - must be
// dropped), and one TPDO map (0x1A00) with one real object (0x6000/01, 16
// bits).
const SYNTH_EDS: &str = "\
[DeviceInfo]
VendorName=Acme
ProductName=IO16 Combo

[1018sub1]
DefaultValue=0x0000002A
[1018sub2]
DefaultValue=0x000000FF
[1018sub3]
DefaultValue=0x00000003

[6000sub1]
ParameterName=Digital Inputs

[6200sub1]
ParameterName=Digital Outputs

[6000]
ParameterName=Read Inputs 16-bit

[6200]
ParameterName=Write Outputs 8-bit

[1600sub0]
DefaultValue=2
[1600sub1]
DefaultValue=0x62000108
[1600sub2]
DefaultValue=0x00000008

[1A00sub0]
DefaultValue=1
[1A00sub1]
DefaultValue=0x60000110
";

fn descriptor() -> (String, String, Value) {
    let (descriptor_id, text) = to_descriptor(SYNTH_EDS, None).expect("a descriptor");
    let doc = load(&text);
    (descriptor_id, text, doc)
}

#[test]
fn test_identity_and_shape() {
    let (descriptor_id, _, doc) = descriptor();
    // The RETURNED id is composed; the FILE declares the two halves it
    // composes from (catalog/README.md, 2026-09-10).
    assert_eq!(descriptor_id, "acme.io16_combo");
    assert_eq!(doc["schema"], "wasmplc/v0");
    assert_eq!(doc["type"], "io-module");
    assert_eq!(doc["identity"]["manufacturer"], "acme");
    assert_eq!(doc["identity"]["id"], "io16_combo");
    // descriptors are unversioned (2026-08-11) - an emitted version would
    // fail the catalog editor's save validation
    assert!(doc["identity"].get("version").is_none());
    assert_eq!(doc["identity"]["bus"], "can");
    assert_eq!(doc["identity"]["driver"], "canopen");
    // modern field names (not the pre-rename name/protocol)
    assert!(doc["identity"].get("description").is_some());
    assert!(doc["identity"].get("protocol").is_none());
    // 0x1018 identity carried for the commissioning check
    assert_eq!(
        doc["canopen"],
        json!({"vendor_id": 0x2A, "product_code": 0xFF, "revision": 3})
    );
    assert_eq!(doc["params"]["node_id"]["type"], "u7");
}

#[test]
fn test_pdo_extraction_direction_and_padding() {
    let (_, _, doc) = descriptor();
    let pdos = doc["pdo"].as_array().expect("pdo entries");
    // the 8-bit padding entry (index 0) is dropped; two real objects remain
    assert_eq!(pdos.len(), 2);
    let by_direction = |direction: &str| {
        pdos.iter()
            .find(|pdo| pdo["direction"] == direction)
            .expect("an entry")
    };

    let out = by_direction("output"); // RxPDO 0x1600 -> master->slave -> output
    assert_eq!(
        (&out["index"], &out["subindex"], &out["length_bits"]),
        (&json!(0x6200), &json!(0x01), &json!(8))
    );
    assert_eq!(out["name"], "write_outputs_8_bit");

    let inp = by_direction("input"); // TxPDO 0x1A00 -> slave->master -> input
    assert_eq!(
        (&inp["index"], &inp["subindex"], &inp["length_bits"]),
        (&json!(0x6000), &json!(0x01), &json!(16))
    );
    assert_eq!(inp["name"], "read_inputs_16_bit");
}

#[test]
fn test_no_active_mappings_still_valid() {
    let eds = "[DeviceInfo]\nProductName=Empty Slave\n[1600sub0]\nDefaultValue=0\n";
    let (descriptor_id, text) = to_descriptor(eds, None).expect("a descriptor");
    let doc = load(&text); // must still be valid YAML
                           // An EDS naming no vendor still needs a manufacturer half - `unknown`
                           // is a value the operator will notice and fix, where a missing field
                           // would only surface as a 422 at save time.
    assert_eq!(descriptor_id, "unknown.empty_slave");
    assert_eq!(doc["identity"]["manufacturer"], "unknown");
    assert_eq!(doc["identity"]["id"], "empty_slave");
    assert!(doc.get("pdo").is_none()); // no pdo list emitted
    assert_eq!(doc["identity"]["driver"], "canopen");
}

/// An override names the WHOLE id and is split back into the halves the
/// descriptor declares - the file is the two fields, the id is what they
/// compose to.
#[test]
fn test_id_override() {
    let (descriptor_id, text) =
        to_descriptor(SYNTH_EDS, Some("raspihats.io16")).expect("a descriptor");
    let identity = load(&text)["identity"].clone();
    assert_eq!(descriptor_id, "raspihats.io16");
    assert_eq!(identity["manufacturer"], "raspihats");
    assert_eq!(identity["id"], "io16");
}

/// A product or vendor name is the vendor's text, quoted whatever it looks
/// like - `NO`, `0x10` or one with a quote and a colon in it - so YAML
/// never reads it as something else.
#[test]
fn test_a_vendor_string_stays_a_string() {
    let eds =
        "[DeviceInfo]\nVendorName=NO\nProductName=0x10 \"Mk: 2\"\n[1600sub0]\nDefaultValue=0\n";
    let (_, text) = to_descriptor(eds, None).expect("a descriptor");
    assert_eq!(
        load(&text)["identity"]["description"],
        "0x10 \"Mk: 2\" (NO)"
    );
}
