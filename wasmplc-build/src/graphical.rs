//! graphical - build a project's graphical documents without a browser
//! (../graphical.py).
//!
//! The graph->ST generator for `.sfc`/`.fbd`/`.ld` - and the block reader
//! for `.lblk` (spec/blockly.md) - is TypeScript and lives in the
//! Workbench (spec/graphical-languages.md §3). That made the browser a
//! required build step: a project directory of plain files could not be
//! built from a checkout, which meant no CI and no `plctest` on a diagram.
//!
//! This module closes that gap the way the vendors who do it well do -
//! Beremiz ships a CLI over its own generator rather than a second one - by
//! running the SAME TypeScript through Node, bundled at
//! `wasmplc-toolchain/wasmplc-build/graphical/generate.mjs`. There is still exactly one
//! implementation of the generator, so a diagram cannot compile one way in
//! the browser and another way in CI. See spec/graphical-languages.md §12
//! for the alternatives that were rejected and why. Only the Python wrapper
//! is ported; the bundle stays JavaScript.
//!
//! ```ignore
//! let files = generate_project(Path::new("examples/demo_ld_project"))?; // [(name, content)]
//! ```
//!
//! Public API:
//! - [`GeneratorError`]: the generator could not run, or the document is
//!   invalid; `Display` is the Python's message.
//! - [`EXIT_DOCUMENT`] (2), [`GRAPHICAL_SUFFIXES`].
//! - [`toolchain_dir`]`()`, [`repo_root`]`()`, [`generator_path`]`()`,
//!   [`workbench_dir`]`()`: the Python's `TOOLCHAIN_DIR`, `REPO_ROOT`,
//!   `GENERATOR`, `WORKBENCH_DIR` - the toolchain directory found at run
//!   time, as the build finds it (`crate::build::toolchain_dir`).
//! - [`node_executable`]`() -> Option<PathBuf>`: `$WASMPLC_NODE`, else
//!   `node` on PATH.
//! - [`generator_available`]`() -> (bool, String)`: (usable, reason).
//! - [`build_generator`]`(out_dir: Option<&Path>) -> Result<PathBuf,
//!   GeneratorError>`: rebuild the bundle, return the .mjs path.
//! - [`generate_project`]`(project_dir: &Path) -> Result<Vec<(String,
//!   String)>, GeneratorError>`: the build payload.
//! - [`is_graphical`]`(path: &Path) -> bool`.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

/// The exit code the CLI uses for "your diagram is invalid" as opposed to
/// "your command line is wrong" - kept in sync with headless-cli.ts.
pub const EXIT_DOCUMENT: i32 = 2;

/// The suffixes of the documents the generator turns into ST, lowercase.
pub const GRAPHICAL_SUFFIXES: [&str; 4] = [".sfc", ".fbd", ".ld", ".lblk"];

/// The generator could not run, or the document is invalid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeneratorError(pub String);

impl std::fmt::Display for GeneratorError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for GeneratorError {}

/// The toolchain directory, where the Python found itself: found at run
/// time, as the build finds it (`WASMPLC_TOOLCHAIN_DIR`, else the
/// checkout the binary was built in, else this crate's folder) - an
/// installed binary has no build tree. One function decides it for both:
/// [`crate::build::toolchain_dir`].
pub fn toolchain_dir() -> PathBuf {
    crate::build::toolchain_dir()
}

/// The repository the toolchain is in.
pub fn repo_root() -> PathBuf {
    toolchain_dir()
        .parent()
        .map_or_else(toolchain_dir, Path::to_path_buf)
}

/// The bundled generator, `wasmplc-toolchain/wasmplc-build/graphical/generate.mjs`.
pub fn generator_path() -> PathBuf {
    toolchain_dir().join("graphical").join("generate.mjs")
}

/// The Workbench, whose TypeScript the bundle is built from: the
/// engineering server's (`WASMPLC_SERVER_DIR`, or `wasmplc-server` beside
/// this repository). Only making the bundle again needs it; a build runs
/// the committed bundle.
pub fn workbench_dir() -> PathBuf {
    std::env::var_os("WASMPLC_SERVER_DIR")
        .filter(|named| !named.is_empty())
        .map_or_else(
            || {
                repo_root()
                    .parent()
                    .map_or_else(repo_root, Path::to_path_buf)
                    .join("wasmplc-server")
            },
            PathBuf::from,
        )
        .join("workbench")
}

/// `shutil.which`: the first file of that name on PATH that may be run.
fn on_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|directory| directory.join(name))
        .find(|candidate| is_executable(candidate))
}

#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata()
        .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn is_executable(path: &Path) -> bool {
    path.is_file()
}

/// The node the generator runs on: `$WASMPLC_NODE` when set and not
/// empty, else `node` on PATH.
pub fn node_executable() -> Option<PathBuf> {
    match std::env::var_os("WASMPLC_NODE") {
        Some(node) if !node.is_empty() => Some(PathBuf::from(node)),
        _ => on_path("node"),
    }
}

/// (usable, reason). Callers skip gracefully rather than failing when
/// Node isn't installed - the same convention `matiec_paths` uses for
/// matiec, since neither is vendored.
pub fn generator_available() -> (bool, String) {
    if node_executable().is_none() {
        return (
            false,
            "node not found on PATH (set $WASMPLC_NODE to override)".to_owned(),
        );
    }
    let generator = generator_path();
    if !generator.exists() {
        return (
            false,
            format!(
                "{} is missing - run `pnpm run build:generator` in workbench/",
                generator.display()
            ),
        );
    }
    (true, String::new())
}

/// Python's `str.strip()`: whitespace as Python has it, the information
/// separators U+001C..U+001F too.
fn python_strip(text: &str) -> &str {
    text.trim_matches(|c: char| c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c))
}

/// Rebuild the bundle from the TypeScript and return the .mjs path.
///
/// `out_dir` redirects the output - the freshness test builds to a temp
/// directory and compares, so a stale-bundle failure REPORTS the drift
/// instead of silently committing it by overwriting the artifact it was
/// about to check. Where the Python raised `CalledProcessError`, this
/// answers a [`GeneratorError`] naming the command, its exit and its
/// output.
pub fn build_generator(out_dir: Option<&Path>) -> Result<PathBuf, GeneratorError> {
    let mut command = Command::new("npx");
    command.args(["vite", "build", "--config", "vite.config.generator.ts"]);
    if let Some(out_dir) = out_dir {
        let resolved = std::path::absolute(out_dir).unwrap_or_else(|_| out_dir.to_path_buf());
        command.arg("--outDir").arg(resolved);
    }
    let done = command
        .current_dir(workbench_dir())
        .output()
        .map_err(|error| {
            GeneratorError(format!(
            "cannot run npx (install Node with npm, then `pnpm install` in workbench/): {error}"
        ))
        })?;
    if !done.status.success() {
        return Err(GeneratorError(format!(
            "`npx vite build --config vite.config.generator.ts` failed ({}): {}{}",
            done.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&done.stdout),
            String::from_utf8_lossy(&done.stderr),
        )));
    }
    Ok(out_dir
        .map_or_else(
            || {
                generator_path()
                    .parent()
                    .map_or_else(toolchain_dir, Path::to_path_buf)
            },
            Path::to_path_buf,
        )
        .join("generate.mjs"))
}

/// Runs the project's documents through the generator and returns the
/// build payload as [(name, content)] - graphical documents replaced by
/// their generated ST, wasmplc.json re-serialized from the task model,
/// everything else passed through untouched.
pub fn generate_project(project_dir: &Path) -> Result<Vec<(String, String)>, GeneratorError> {
    let (usable, reason) = generator_available();
    let node = node_executable();
    let Some(node) = node.filter(|_| usable) else {
        return Err(GeneratorError(format!(
            "cannot generate ST from graphical documents: {reason}. \
             Build the project in the Workbench and use its .wasm instead, \
             or install Node (see spec/graphical-languages.md §12)."
        )));
    };
    if !project_dir.is_dir() {
        return Err(GeneratorError(format!(
            "{} is not a directory",
            project_dir.display()
        )));
    }

    let done = Command::new(&node)
        .arg(generator_path())
        .arg(project_dir)
        .output()
        .map_err(|error| GeneratorError(format!("cannot run {}: {error}", node.display())))?;
    let stderr = String::from_utf8_lossy(&done.stderr);
    match done.status.code() {
        // The diagram is wrong - surface the generator's own message, which
        // is the same text the Workbench shows as a build error.
        Some(EXIT_DOCUMENT) => return Err(GeneratorError(python_strip(&stderr).to_owned())),
        Some(0) => {}
        // Python's returncode is the negated signal for a killed process.
        code => {
            #[cfg(unix)]
            let code = code.or_else(|| {
                use std::os::unix::process::ExitStatusExt;
                done.status.signal().map(|signal| -signal)
            });
            return Err(GeneratorError(format!(
                "generator failed ({}): {}",
                code.unwrap_or(-1),
                python_strip(&stderr)
            )));
        }
    }
    let payload: Value = serde_json::from_slice(&done.stdout)
        .map_err(|error| GeneratorError(format!("the generator's output is no JSON: {error}")))?;
    let files = payload["files"]
        .as_array()
        .ok_or_else(|| GeneratorError("the generator's output has no list of files".to_owned()))?;
    files
        .iter()
        .map(
            |file| match (file["name"].as_str(), file["content"].as_str()) {
                (Some(name), Some(content)) => Ok((name.to_owned(), content.to_owned())),
                _ => Err(GeneratorError(format!(
                    "a file of the generator's output has no name and content: {file}"
                ))),
            },
        )
        .collect()
}

/// Whether the file is a graphical document - its suffix, any case.
pub fn is_graphical(path: &Path) -> bool {
    // Path.suffix: from the last dot of the name, unless the name starts
    // with it or ends with it.
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    let suffix = match name.rfind('.') {
        Some(at) if at > 0 && at + 1 < name.len() => &name[at..],
        _ => "",
    };
    GRAPHICAL_SUFFIXES.contains(&suffix.to_lowercase().as_str())
}
