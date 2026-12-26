//! The runner started as a compiler: a link to it in the folder of
//! `wasmplc-build`, under the name the build looks for.
//!
//! ```text
//! bin/wasmplc-build
//! bin/wasmplc-wasm-tool
//! bin/zig, iecf, mpy-cross, wasm-opt   links to wasmplc-wasm-tool
//! wasm/cc.wasm, iecf.wasm, ...         the compilers (wasmplc-toolchain)
//! wasm/zig/lib, wasm/zig/rt            zig's headers and C runtime
//! wasm/identity.json                   which zig cc.wasm is the clang of
//! ```

use std::path::{Path, PathBuf};

/// (the name it is started by, its file).
const COMPILERS: [(&str, &str); 4] = [
    ("zig", "cc.wasm"),
    ("iecf", "iecf.wasm"),
    ("mpy-cross", "mpy-cross.wasm"),
    ("wasm-opt", "wasm-opt.wasm"),
];

pub struct Compiler {
    name: &'static str,
    pub wasm: PathBuf,
    /// (where it reads it, the folder here).
    pub folders: Vec<(&'static str, PathBuf)>,
}

/// What a call of a compiler comes to.
pub enum Asked<'a> {
    /// An answer this gives in its place.
    Says(String),
    Runs(&'a [String]),
}

/// The compiler this was started as, or none: started as itself.
pub fn compiler(program: &str) -> Result<Option<Compiler>, String> {
    let name = Path::new(program)
        .file_name()
        .and_then(|name| name.to_str());
    let Some((name, file)) = COMPILERS.into_iter().find(|(known, _)| name == Some(known)) else {
        return Ok(None);
    };
    let link = found(program).ok_or(format!("no {program} on the PATH"))?;
    // The link's folder, not that of what it leads to.
    let link = std::path::absolute(link).map_err(|error| error.to_string())?;
    let folder = link
        .parent()
        .and_then(Path::parent)
        .ok_or(format!("{} is in no folder", link.display()))?
        .join("wasm");
    let folders = match name {
        "zig" => vec![("/zig", folder.join("zig"))],
        _ => Vec::new(),
    };
    Ok(Some(Compiler {
        name,
        wasm: folder.join(file),
        folders,
    }))
}

/// `program` as a path: a bare name is the one on the PATH, as the shell
/// found it.
fn found(program: &str) -> Option<PathBuf> {
    if program.contains('/') {
        return Some(PathBuf::from(program));
    }
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|folder| folder.join(program))
        .find(|path| path.is_file())
}

impl Compiler {
    /// `cc.wasm` is the part of zig a build uses, `zig cc`; which zig's it
    /// is stands beside it.
    pub fn asked<'a>(&self, arguments: &'a [String]) -> Result<Asked<'a>, String> {
        if self.name != "zig" {
            return Ok(Asked::Runs(arguments));
        }
        match arguments.split_first() {
            Some((command, rest)) if command == "cc" => Ok(Asked::Runs(rest)),
            Some((command, [])) if command == "version" => self.zig_version().map(Asked::Says),
            _ => Err("zig in WebAssembly is `zig cc` and `zig version` alone".to_owned()),
        }
    }

    fn zig_version(&self) -> Result<String, String> {
        let path = self.wasm.with_file_name("identity.json");
        let why = |error: &dyn std::fmt::Display| format!("{}: {error}", path.display());
        let text = std::fs::read_to_string(&path).map_err(|error| why(&error))?;
        let identity: serde_json::Value =
            serde_json::from_str(&text).map_err(|error| why(&error))?;
        identity["cc"]["version"]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| why(&"it names no version of cc"))
    }
}
