//! Every wasm module is built by zig's clang, at the one version wasm_cc
//! pins (DEVELOPMENT.md "Why zig, pinned").
//!
//! The tests that need the zig itself fail, saying what to install, when
//! there is none: the search's places are the toolchain's (wasm_cc's
//! module doc) - set WASMPLC_ZIG, or VIRTUAL_ENV to an environment with
//! the pinned `ziglang`, to point it at one.
//!
//! The pin is one line, [`ZIG_VERSION`]; the `ziglang` pin the kit's
//! pyproject.toml held went with the kit's Python (2026-12-17).

use std::path::{Path, PathBuf};

use wasmplc_modkit::wasm_cc::{
    find_zig, identity, zig_binary, zig_cc, zig_version, ZigSearch, ZIG_VERSION,
};

fn modkit_dir() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

#[test]
fn test_this_environment_has_the_pinned_zig() {
    if let Err(why) = zig_binary() {
        panic!("{why}");
    }
    assert_eq!(zig_version().as_deref(), Some(ZIG_VERSION));
}

#[test]
fn test_the_compiler_is_zig_for_each_target() {
    let zig = zig_binary().unwrap_or_else(|why| panic!("{why}"));
    for target in ["wasm32-freestanding", "wasm32-wasi"] {
        let argv = zig_cc(target).unwrap();
        assert_eq!(
            argv,
            [
                zig.clone().into_os_string(),
                "cc".into(),
                format!("--target={target}").into()
            ]
        );
    }
    assert_eq!(
        identity(),
        serde_json::json!({"name": "zig", "version": ZIG_VERSION})
    );
}

/// A Python environment holding a `ziglang` wheel of `version`: its
/// binary a script that says that version, as `zig version` does.
fn fake_environment(root: &Path, version: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let packages = root.join("lib/python3.12/site-packages");
    std::fs::create_dir_all(packages.join("ziglang")).unwrap();
    std::fs::create_dir_all(packages.join(format!("ziglang-{version}.dist-info"))).unwrap();
    let zig = packages.join("ziglang/zig");
    std::fs::write(&zig, format!("#!/bin/sh\necho {version}\n")).unwrap();
    std::fs::set_permissions(&zig, std::fs::Permissions::from_mode(0o755)).unwrap();
    root.to_path_buf()
}

#[test]
fn test_no_zig_or_another_is_refused_by_name() {
    let dir = tempfile::tempdir().unwrap();
    let nothing = ZigSearch::default();
    let other = ZigSearch {
        python_environments: vec![fake_environment(dir.path(), "0.16.0")],
        ..ZigSearch::default()
    };
    for (search, found) in [(nothing, None), (other, Some("0.16.0"))] {
        let text = find_zig(&search).unwrap_err().to_string();
        assert!(text.contains(&format!("ziglang=={ZIG_VERSION}")), "{text}");
        match found {
            None => assert!(text.contains("no zig"), "{text}"),
            Some(found) => assert!(
                text.contains(&format!("zig {found} is installed")),
                "{text}"
            ),
        }
    }
}

#[test]
fn a_wheel_at_the_pin_is_used_and_one_named_is_the_only_one_looked_at() {
    let dir = tempfile::tempdir().unwrap();
    let pinned = fake_environment(&dir.path().join("pinned"), ZIG_VERSION);
    let older = fake_environment(&dir.path().join("older"), "0.16.0");
    let search = ZigSearch {
        python_environments: vec![older.clone(), pinned.clone()],
        ..ZigSearch::default()
    };
    assert_eq!(
        find_zig(&search).unwrap(),
        pinned.join("lib/python3.12/site-packages/ziglang/zig")
    );
    let named_older = ZigSearch {
        named: Some(older.join("lib/python3.12/site-packages/ziglang/zig")),
        ..search.clone()
    };
    let text = find_zig(&named_older).unwrap_err().to_string();
    assert!(
        text.starts_with("zig 0.16.0 is installed (WASMPLC_ZIG="),
        "{text}"
    );
    let named_nothing = ZigSearch {
        named: Some(dir.path().join("no-such-zig")),
        ..search
    };
    let text = find_zig(&named_nothing).unwrap_err().to_string();
    assert!(text.contains("does not run as a zig"), "{text}");
}

/// Scripts (the HMI's build.sh, the packaging scripts, run-config.sh,
/// the scan engine suite's zig search) take the version with sed: the
/// line they read must stay in that form, on one line. It is the only
/// place the pin is written.
#[test]
fn test_the_hmi_build_reads_the_same_pin() {
    let source = std::fs::read_to_string(modkit_dir().join("src/wasm_cc.rs")).unwrap();
    let line = format!("pub const ZIG_VERSION: &str = \"{ZIG_VERSION}\";");
    assert!(source.lines().any(|l| l == line), "{line}");
}
