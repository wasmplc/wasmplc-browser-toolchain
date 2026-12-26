//! What the tests that drive programs with plctest share: the build
//! options for a compiler, the examples, and reading an assertion's panic.
//! Declared by each with `#[path = "support/plctest_harness.rs"] mod
//! plctest_harness;` beside `mod support;`.
#![allow(dead_code)]

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};

use wasmplc_toolchain::graphical::generator_available;
use wasmplc_toolchain::plctest::{BuildOptions, PlcProgram};

use super::support::{build_binary, isolated_cache_home, toolchain_dir, Compiler};

/// wasmplc-toolchain/wasmplc-build/examples.
pub fn examples() -> PathBuf {
    toolchain_dir().join("examples")
}

/// What plctest's builds are told for `compiler` - what the Python
/// suite's `compiler` fixture set in the environment, here on the build's
/// own command: the compiler, matiec's paths, iecf's binary, this test
/// binary's cache, and the `wasmplc-build` cargo built for the tests.
pub fn build_options(compiler: &Compiler) -> BuildOptions {
    let mut environment = compiler.environment.clone();
    environment.push((
        "XDG_CACHE_HOME".into(),
        isolated_cache_home().to_string_lossy().into_owned(),
    ));
    let flag = |name: &str| {
        compiler
            .flags
            .iter()
            .position(|f| f == name)
            .and_then(|at| compiler.flags.get(at + 1))
            .cloned()
    };
    BuildOptions {
        compiler: Some(compiler.name.to_owned()),
        matiec_bin: flag("--matiec-bin"),
        matiec_lib: flag("--matiec-lib"),
        build_binary: Some(build_binary()),
        environment,
        ..BuildOptions::default()
    }
}

/// `source` built with `compiler` and loaded: a failure to is the test's.
pub fn build(source: &Path, compiler: &Compiler) -> PlcProgram {
    PlcProgram::build(source, &build_options(compiler))
        .unwrap_or_else(|why| panic!("[{}] {}: {why}", compiler.name, source.display()))
}

/// Whether the graphical generator can run; if not, says why, as the
/// Python's `pytest.skip(generator_available()[1])`.
pub fn generator_or_skip(test: &str) -> bool {
    let (available, why) = generator_available();
    if !available {
        eprintln!("{test}: skipped: {why}");
    }
    available
}

/// The message `body` panicked with (`pytest.raises(AssertionError) as
/// e`), or a failure that says it did not.
pub fn panic_message(body: impl FnOnce()) -> String {
    match catch_unwind(AssertUnwindSafe(body)) {
        Ok(()) => panic!("expected an assertion to fail, and none did"),
        Err(payload) => payload
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| payload.downcast_ref::<&str>().map(|s| (*s).to_owned()))
            .unwrap_or_default(),
    }
}
