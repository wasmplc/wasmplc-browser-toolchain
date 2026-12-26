//! The module kit: what every wasm module WasmPLC runs is built with
//! (README.md).
//!
//! - [`wasm_cc`] - the one C compiler: zig's clang at the version
//!   [`wasm_cc::ZIG_VERSION`] pins.
//! - [`wasm_sections`] - reading and writing a module's custom sections
//!   (spec/abi.md §4).
//! - [`gen_layout`] - the process-image layout a program's I/O map gives.
//! - [`process`] - running another program, natively or through the
//!   browser host (WASI).
//! - [`python_text`] - text as Python writes it (`json.dumps`, `repr`), so
//!   that what the Rust toolchain generates is byte for byte what the
//!   Python one did: the modules it builds, and the messages people read.

pub mod gen_layout;
pub mod process;
pub mod py_heap;
pub mod python_text;
pub mod wasm_cc;
pub mod wasm_sections;
