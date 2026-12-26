//! `wasmplc-build`: build.py's command line (src/build/): the subcommands
//! `spec`, `st`, `toolchain` and `configuration`, their flags, texts and
//! exit codes.

fn main() {
    // WASI (the browser) has no temporary directory of its own: TMPDIR's,
    // else /tmp, for the build's temporary files.
    #[cfg(target_os = "wasi")]
    let _ = tempfile::env::override_temp_dir(std::path::Path::new(
        &std::env::var_os("TMPDIR").unwrap_or_else(|| "/tmp".into()),
    ));
    let argv: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    std::process::exit(wasmplc_toolchain::build::run(&argv));
}
