//! A compiler built to WebAssembly, run where a native one would be: the
//! same file on every machine, and the one the browser runs.
//!
//! A tool whose path ends in `.wasm` is started through `wasmplc-wasm-tool`
//! (wasm-tool/), which runs it in Wasmtime: a command like any other, so the
//! sandbox, the limits and the time a build is given hold for it unchanged,
//! and one that crashes takes nothing with it.

use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// The program that runs them: beside `wasmplc-build`.
pub const RUNNER: &str = "wasmplc-wasm-tool";

pub fn is_wasm(tool: &str) -> bool {
    tool.ends_with(".wasm")
}

/// The folder of the program that asks, where the runner is too.
pub fn beside_this_program() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|program| program.parent().map(Path::to_path_buf))
        .unwrap_or_default()
}

/// What `tool` is started as: itself, or a `.wasm` by the runner in
/// `runner_folder`.
pub fn command_of(tool: &str, runner_folder: &Path) -> Vec<String> {
    if !is_wasm(tool) {
        return vec![tool.to_owned()];
    }
    let runner = runner_folder.join(RUNNER);
    vec![runner.to_string_lossy().into_owned(), tool.to_owned()]
}

/// Where the machine code of `tool` is kept, once it has been prepared
/// (`wasmplc-wasm-tool --prepare`): beside the tool, where no build may
/// write - it is run as it is found. Its name has the tool's size and the
/// time it was last changed, so that a replaced tool is never run by the
/// code of the one before.
pub fn prepared_path(tool: &Path) -> std::io::Result<PathBuf> {
    let real = std::fs::canonicalize(tool)?;
    let found = std::fs::metadata(&real)?;
    let changed = found.modified()?.duration_since(UNIX_EPOCH);
    let changed = changed.map_err(std::io::Error::other)?;
    let name = real.file_stem().unwrap_or_default().to_string_lossy();
    Ok(real.with_file_name(format!(
        "{name}.{}-{}.{:09}.cwasm",
        found.len(),
        changed.as_secs(),
        changed.subsec_nanos()
    )))
}

/// The flags `target` needs from a wamrc in WebAssembly beyond its own: for
/// "this device", which one that is. A native wamrc asks the CPU; in
/// WebAssembly there is none to ask.
pub fn wamrc_flags_of(tool: &str, target: &str) -> Vec<String> {
    if !is_wasm(tool) || target != "host" {
        return Vec::new();
    }
    let machine = match std::env::consts::ARCH {
        "aarch64" => "aarch64v8",
        other => other,
    };
    vec![format!("--target={machine}")]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wasm_tool_is_started_by_the_runner_and_any_other_is_itself() {
        let folder = Path::new("/usr/lib/wasmplc/server/bin");
        assert_eq!(command_of("/opt/wamrc", folder), ["/opt/wamrc"]);
        assert_eq!(
            command_of("/opt/wamrc.wasm", folder),
            [
                "/usr/lib/wasmplc/server/bin/wasmplc-wasm-tool",
                "/opt/wamrc.wasm"
            ]
        );
    }

    #[test]
    fn a_replaced_tool_has_other_prepared_code() {
        let folder = tempfile::tempdir().unwrap();
        let tool = folder.path().join("wamrc-2.4.6.wasm");
        std::fs::write(&tool, b"\0asm").unwrap();
        let before = prepared_path(&tool).unwrap();
        assert_eq!(
            before.parent(),
            Some(&*std::fs::canonicalize(folder.path()).unwrap())
        );
        std::fs::write(&tool, b"\0asm\x01").unwrap();
        assert_ne!(before, prepared_path(&tool).unwrap());
    }

    #[test]
    fn only_a_wasm_wamrc_is_told_which_machine_this_is() {
        assert!(wamrc_flags_of("/opt/wamrc", "host").is_empty());
        assert!(wamrc_flags_of("/opt/wamrc.wasm", "esp32s3").is_empty());
        assert_eq!(wamrc_flags_of("/opt/wamrc.wasm", "host").len(), 1);
    }
}
