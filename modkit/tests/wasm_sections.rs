//! wasm_sections: what it writes is what wasm_sections.py wrote (the
//! expected bytes below are the Python's), and what it reads back.

use serde_json::json;
use wasmplc_modkit::wasm_sections::{
    custom_section, inject_identity_and_symbols, leb128_u, leb128_u_read, read_custom_section,
    DEFAULT_DEBUG_KIND,
};

const HEADER: &[u8] = b"\0asm\x01\0\0\0";

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[test]
fn numbers_are_unsigned_leb128() {
    for (n, expected) in [
        (0, "00"),
        (127, "7f"),
        (128, "8001"),
        (300, "ac02"),
        (16384, "808001"),
        (u64::MAX, "ffffffffffffffffff01"),
    ] {
        assert_eq!(hex(&leb128_u(n)), expected, "{n}");
        assert_eq!(
            leb128_u_read(&leb128_u(n), 0),
            Some((n, expected.len() / 2))
        );
    }
    assert_eq!(leb128_u_read(&[0x80], 0), None);
}

#[test]
fn the_sections_are_appended_as_the_python_did() {
    let out = inject_identity_and_symbols(
        HEADER,
        &json!({"name": "é"}),
        &json!([{"path": "A"}]),
        Some(&json!([])),
        None,
        Some(&["m.py".to_owned()]),
        "st-debug",
    );
    assert_eq!(
        hex(&out),
        "0061736d010000000023107761736d706c632e6964656e746974797b226e616d65223a20225c7530306539227d\
         001f0f7761736d706c632e73796d626f6c735b7b2270617468223a202241227d5d\
         00100d7761736d706c632e7461736b735b5d\
         003d0d7761736d706c632e64656275677b226b696e64223a202273742d6465627567222c202276223a20302c20\
         2266696c6573223a205b226d2e7079225d7d"
    );
    assert_eq!(
        read_custom_section(&out, "wasmplc.debug"),
        Some(&br#"{"kind": "st-debug", "v": 0, "files": ["m.py"]}"#[..])
    );
    // Without tasks, io and debug files, those sections are not there at all.
    let plain = inject_identity_and_symbols(
        HEADER,
        &json!({}),
        &json!([]),
        None,
        None,
        None,
        DEFAULT_DEBUG_KIND,
    );
    assert_eq!(
        read_custom_section(&plain, "wasmplc.symbols"),
        Some(&b"[]"[..])
    );
    for absent in ["wasmplc.tasks", "wasmplc.io", "wasmplc.debug"] {
        assert_eq!(read_custom_section(&plain, absent), None);
    }
}

#[test]
fn a_section_is_read_past_others_and_a_short_module_has_none() {
    let mut module = HEADER.to_vec();
    module.extend(custom_section("a", b"AA"));
    module.extend([1, 3, 0, 0, 0]); // a type section of three bytes
    module.extend(custom_section("b", b"B"));
    assert_eq!(read_custom_section(&module, "a"), Some(&b"AA"[..]));
    assert_eq!(read_custom_section(&module, "b"), Some(&b"B"[..]));
    assert_eq!(read_custom_section(&module, "c"), None);
    assert_eq!(read_custom_section(b"\0asm\x02\0\0\0", "a"), None);
    // Cut anywhere: an answer, never a panic. Where the Python raised
    // IndexError, "not there".
    for cut in 0..module.len() {
        let _ = read_custom_section(&module[..cut], "b");
    }
    assert_eq!(
        read_custom_section(&module[..module.len() - 1], "b"),
        Some(&b""[..])
    );
}
