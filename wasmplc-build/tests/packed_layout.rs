//! matiec_symbols::packed_layout in isolation, as test_packed_layout.py
//! checks it: address-derived offsets/bits, the I ‖ Q ‖ M space math,
//! every rejection case, and the Q/M overlap warning. No matiec needed -
//! fields are built the same shape parse_located_variables produces.

use wasmplc_toolchain::matiec_symbols::{
    packed_layout, packed_layout_with_warnings, LocatedVariable, PackedSpaces,
};

fn field(
    c_name: &str,
    iec_type: &str,
    io_class: &str,
    size_class: &str,
    address: &[i128],
) -> LocatedVariable {
    LocatedVariable {
        c_name: c_name.into(),
        iec_type: iec_type.into(),
        flags: Vec::new(),
        io_class: io_class.into(),
        size_class: size_class.into(),
        address: address.to_vec(),
    }
}

#[test]
fn test_address_derived_offsets_and_spaces() {
    let fields = [
        field("__IX0_3", "BOOL", "I", "X", &[0, 3]),
        field("__IB0", "BYTE", "I", "B", &[0]), // aliases the same I byte
        field("__IW2", "WORD", "I", "W", &[2]), // I bytes 2-3
        field("__QX0_1", "BOOL", "Q", "X", &[0, 1]),
        field("__QW0", "WORD", "Q", "W", &[0]), // aliases Q bytes 0-1
        field("__MD0", "DINT", "M", "D", &[0]),
    ];
    let (laid_out, spaces) = packed_layout(&fields).unwrap();
    assert_eq!(
        spaces,
        PackedSpaces {
            i_bytes: 4,
            q_base: 4,
            m_base: 6,
            size: 10
        }
    );
    let by_name = |name: &str| laid_out.iter().find(|f| f.c_name == name).unwrap();
    assert_eq!(
        (by_name("__IX0_3").offset, by_name("__IX0_3").bit),
        (0, Some(3))
    );
    assert_eq!((by_name("__IB0").offset, by_name("__IB0").bit), (0, None));
    assert_eq!(by_name("__IW2").offset, 2);
    assert_eq!(
        (by_name("__QX0_1").offset, by_name("__QX0_1").bit),
        (4, Some(1))
    );
    assert_eq!(by_name("__QW0").offset, 4); // same byte as QX0_1 -- the aliasing
    assert_eq!(by_name("__MD0").offset, 6);
}

#[test]
fn test_empty_layout() {
    let (laid_out, spaces) = packed_layout(&[]).unwrap();
    assert!(laid_out.is_empty());
    assert_eq!(
        spaces,
        PackedSpaces {
            i_bytes: 0,
            q_base: 0,
            m_base: 0,
            size: 0
        }
    );
}

#[test]
fn test_rejections() {
    let cases = [
        (field("__IX1_2_3", "BOOL", "I", "X", &[1, 2, 3]), "byte.bit"), // hierarchical
        (field("__IX5", "BOOL", "I", "X", &[5]), "byte.bit"),           // bare-bit form
        (field("__IX0_8", "BOOL", "I", "X", &[0, 8]), "0..7"),
        (field("__IX0_0", "INT", "I", "X", &[0, 0]), "must be BOOL"),
        (field("__IW0", "DINT", "I", "W", &[0]), "2-byte location"), // width mismatch
        (
            field("__IW0_1", "WORD", "I", "W", &[0, 1]),
            "single byte index",
        ),
        (
            field("__IW30000", "WORD", "I", "W", &[32767]),
            "per-space cap",
        ),
    ];
    for (f, expected) in cases {
        let error = packed_layout(std::slice::from_ref(&f)).expect_err(&f.c_name);
        assert!(
            error.message().contains(expected),
            "{}: {}",
            f.c_name,
            error.message()
        );
    }
}

#[test]
fn test_q_overlap_warns_but_builds() {
    let fields = [
        field("__QX0_0", "BOOL", "Q", "X", &[0, 0]),
        field("__QW0", "WORD", "Q", "W", &[0]),
    ];
    let (laid_out, _, warnings) = packed_layout_with_warnings(&fields).unwrap();
    assert_eq!(laid_out.len(), 2); // warned, not rejected
    let err = warnings.join("\n");
    assert!(
        err.contains("overlap") && err.contains("%QX0.0") && err.contains("%QW0"),
        "{err}"
    );
}

/// Overlapping INPUT views are the aliasing feature itself - never warned
/// about (nothing writes them from the program side).
#[test]
fn test_i_overlap_is_silent() {
    let fields = [
        field("__IX0_0", "BOOL", "I", "X", &[0, 0]),
        field("__IW0", "WORD", "I", "W", &[0]),
    ];
    let (laid_out, _, warnings) = packed_layout_with_warnings(&fields).unwrap();
    assert_eq!(laid_out.len(), 2);
    assert!(warnings.is_empty());
}
