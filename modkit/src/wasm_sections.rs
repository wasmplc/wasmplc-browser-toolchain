//! Append wasmplc.identity / wasmplc.symbols / wasmplc.tasks custom
//! sections to a compiled wasm32 module, and read them back
//! (wasmplc-core/spec/abi.md §4) - wasm_sections.py, ported.
//!
//! The single implementation of this, so that what writes a section and
//! what reads it cannot drift (see [`crate::gen_layout`] for the same
//! reasoning applied to byte offsets). The reader is the Rust server's
//! (wasmplc-server's `wasm_sections.rs`), which reads a module as the
//! Python did.
//!
//! # Public API
//!
//! - `pub fn leb128_u(n: u64) -> Vec<u8>`
//! - `pub fn custom_section(name: &str, payload: &[u8]) -> Vec<u8>`
//! - `pub fn inject_identity_and_symbols(wasm_bytes: &[u8], identity: &Value,
//!   symbols: &Value, tasks: Option<&Value>, io: Option<&Value>,
//!   debug_files: Option<&[String]>, debug_kind: &str) -> Vec<u8>` -
//!   `debug_kind` is `"py-debug"` where the Python's default was taken
//!   ([`DEFAULT_DEBUG_KIND`])
//! - `pub fn with_requires(module: &[u8], requires: &Value) -> Vec<u8>` -
//!   the `wasmplc.requires` section ([`REQUIRES_SECTION`])
//! - `pub fn read_custom_section<'a>(module: &'a [u8], name: &str) -> Option<&'a [u8]>`
//! - `pub fn leb128_u_read(buf: &[u8], pos: usize) -> Option<(u64, usize)>`
//!
//! Where the Python raised IndexError - a module cut short inside a
//! section's header - these answer None: "not there", which is what the
//! Python's reader promised its callers anyway.

use serde_json::{json, Value};

use crate::python_text::dumps;

/// How every module this reads starts: `\0asm`, version 1.
const MODULE_HEADER: &[u8; 8] = b"\0asm\x01\0\0\0";

/// `inject_identity_and_symbols`'s `debug_kind` when it is not said.
pub const DEFAULT_DEBUG_KIND: &str = "py-debug";

/// `n` as unsigned LEB128.
pub fn leb128_u(n: u64) -> Vec<u8> {
    let mut out = Vec::new();
    let mut n = n;
    loop {
        let byte = (n & 0x7f) as u8;
        n >>= 7;
        if n != 0 {
            out.push(byte | 0x80);
        } else {
            out.push(byte);
            return out;
        }
    }
}

/// A whole custom section: id 0, its size, its name, its payload.
pub fn custom_section(name: &str, payload: &[u8]) -> Vec<u8> {
    let name_bytes = name.as_bytes();
    let mut body = leb128_u(name_bytes.len() as u64);
    body.extend_from_slice(name_bytes);
    body.extend_from_slice(payload);
    let mut out = vec![0x00];
    out.extend(leb128_u(body.len() as u64));
    out.extend(body);
    out
}

/// Custom sections are valid anywhere in a wasm module per the spec;
/// appending after the last standard section is the simplest legal
/// placement and is what every WAMR/wasmtime/browser engine accepts.
///
/// `tasks` is omitted (no wasmplc.tasks section at all) rather than
/// written as an empty array when the module has no per-task profiling
/// support (wasmplc-core/spec/abi.md §3) - distinguishes "this module
/// predates/doesn't have task metadata" from "this CONFIGURATION genuinely
/// has zero tasks", which can't actually happen but shouldn't be conflated
/// with the former regardless. `io` (wasmplc-core/spec/abi.md §5b) follows
/// the same "omitted, not empty" convention - most projects have no
/// io_map.json at all.
pub fn inject_identity_and_symbols(
    wasm_bytes: &[u8],
    identity: &Value,
    symbols: &Value,
    tasks: Option<&Value>,
    io: Option<&Value>,
    debug_files: Option<&[String]>,
    debug_kind: &str,
) -> Vec<u8> {
    let mut out = wasm_bytes.to_vec();
    out.extend(custom_section(
        "wasmplc.identity",
        dumps(identity).as_bytes(),
    ));
    out.extend(custom_section("wasmplc.symbols", dumps(symbols).as_bytes()));
    if let Some(tasks) = tasks {
        out.extend(custom_section("wasmplc.tasks", dumps(tasks).as_bytes()));
    }
    if let Some(io) = io {
        out.extend(custom_section("wasmplc.io", dumps(io).as_bytes()));
    }
    if let Some(files) = debug_files {
        // The debug-artifact marker (wasmplc-server's spec/debugging.md
        // 2b): a module with statement-stepping instrumentation. The scan
        // engine REFUSES to load one - a debug build is simulator-only by
        // construction, and this section is what makes that enforceable
        // rather than aspirational. `files` maps the debugger's breakpoint
        // file INDICES (the bridge's PY_TASKS order) back to the user's
        // file names, so the artifact self-describes and the simulator
        // needs no side channel. `kind` says whose statements stop:
        // "py-debug" Python's, "st-debug" the ST files' of a module iecf
        // built (wasmplc-server's wasmplc-toolchain/wasmplc-build/IECF.md).
        let marker = json!({"kind": debug_kind, "v": 0, "files": files});
        out.extend(custom_section("wasmplc.debug", dumps(&marker).as_bytes()));
    }
    out
}

/// The section that says what a module asks of whatever runs it, beyond
/// what every WasmPLC runtime runs (wasmplc-core spec/abi.md §4): JSON,
/// `{"exceptions": "exnref"}` for one built in Wasm 3.0's exception form.
/// A module without it asks nothing more.
pub const REQUIRES_SECTION: &str = "wasmplc.requires";

/// `module` with its [`REQUIRES_SECTION`] appended. The JSON is written as
/// every section here is ([`dumps`], keys as written), so one build's module
/// is the same bytes as another's.
pub fn with_requires(module: &[u8], requires: &Value) -> Vec<u8> {
    let mut out = module.to_vec();
    out.extend(custom_section(REQUIRES_SECTION, dumps(requires).as_bytes()));
    out
}

/// `at` moved on by a length read from the module, which may be any
/// number at all: past the end rather than around it.
fn moved_on(at: usize, length: u64) -> usize {
    at.saturating_add(usize::try_from(length).unwrap_or(usize::MAX))
}

/// The bytes from `from` up to `to`, as much of that as there is - a
/// Python slice.
fn between(bytes: &[u8], from: usize, to: usize) -> &[u8] {
    let to = to.min(bytes.len());
    bytes.get(from..to).unwrap_or_default()
}

/// The payload of a named custom section (the first of that name), or
/// None.
///
/// [`inject_identity_and_symbols`] is the only place that puts these in;
/// this is the only place that takes them out. Kept beside it so the two
/// cannot drift, and deliberately tolerant: a caller asking a question
/// about a module should get "not there" rather than an error - for what
/// is no module, and for one cut short before the section is found.
pub fn read_custom_section<'a>(module: &'a [u8], name: &str) -> Option<&'a [u8]> {
    if module.get(..MODULE_HEADER.len()) != Some(MODULE_HEADER.as_slice()) {
        return None;
    }
    let mut at = MODULE_HEADER.len();
    while let Some(section_id) = module.get(at) {
        let (size, body) = leb128_u_read(module, at + 1)?;
        let end = moved_on(body, size);
        if *section_id == 0 {
            // custom
            let (name_length, name_at) = leb128_u_read(module, body)?;
            let name_end = moved_on(name_at, name_length);
            // Python's decode("utf-8", "replace").
            if String::from_utf8_lossy(between(module, name_at, name_end)) == name {
                return Some(between(module, name_end, end));
            }
        }
        at = end;
    }
    None
}

/// An unsigned LEB128 at `pos`, and the position after it; None when the
/// bytes end before the number does (where the Python raised IndexError).
///
/// A number written on more bytes than 64 bits take is `u64::MAX`: no
/// length in a module is that large, and it is past every end either way.
pub fn leb128_u_read(buf: &[u8], pos: usize) -> Option<(u64, usize)> {
    let mut result: u64 = 0;
    let mut shift: u32 = 0;
    let mut pos = pos;
    loop {
        let byte = *buf.get(pos)?;
        pos += 1;
        let bits = u64::from(byte & 0x7f);
        // Zeros may go on for as long as they like (`80 80 ... 00`).
        if bits != 0 {
            if shift >= 64 || (bits << shift) >> shift != bits {
                result = u64::MAX;
            } else if result != u64::MAX {
                result |= bits << shift;
            }
        }
        if byte & 0x80 == 0 {
            return Some((result, pos));
        }
        shift = shift.saturating_add(7);
    }
}
