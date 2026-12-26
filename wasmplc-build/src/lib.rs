//! The toolchain: what a project is made into a module with (README.md).
//! Each module here is the Python module of the same name it replaces,
//! function for function, writing the same text byte for byte - the
//! generated C and ST, the custom sections, the messages.

pub mod build;
pub mod eds_import;
pub mod graphical;
pub mod iecf_module;
pub mod loop_check;
pub mod matiec_aux;
pub mod matiec_fb_interface;
pub mod matiec_hints;
pub mod matiec_retain;
pub mod matiec_symbols;
pub mod matiec_tasks;
pub mod matiec_values;
// Run programs on the scan engine: not part of a build, nor of WASI's.
#[cfg(not(target_os = "wasi"))]
pub mod plccompare;
#[cfg(not(target_os = "wasi"))]
pub mod plctest;
pub mod project_globals;
pub mod project_io;
pub mod py_tasks;
#[cfg(not(target_os = "wasi"))]
pub mod scan_engine_client;
pub mod task_config;
pub mod wasmplc_capabilities;
