//! Runs a compiler built to WebAssembly as if it were a command:
//!
//!     wasmplc-wasm-tool wamrc.wasm <its arguments>
//!     wasmplc-wasm-tool --prepare wamrc.wasm ...
//!     wasmplc-wasm-tool --prepare-for x86_64 wamrc.wasm ...
//!     wasmplc-wasm-tool --be-prepared wamrc.wasm ...
//!
//! Started by the name of a compiler - a link to it named `zig`, `iecf`,
//! `mpy-cross` or `wasm-opt`, beside `wasmplc-build` - it is that compiler,
//! from the folder `wasm/` next to the link's own (`named.rs`): what builds
//! programs needs to know nothing of WebAssembly.
//!
//! `--prepare` makes the tool's machine code for this CPU and keeps it
//! beside the tool (seconds, once). Without it every run makes it again
//! first, and says so.
//!
//! `--prepare-for` makes it for every CPU of a kind, `x86_64` or `aarch64`:
//! what a package holds, so that no server spends the gigabyte of memory
//! LLVM's clang takes to prepare. `--be-prepared`, at an install, keeps what
//! is there when it runs on this machine and prepares what is not.
//!
//! WHAT THE TOOL SEES is the folder it is started in and the folders of the
//! paths it is given, and nothing else of this machine: no other file, no
//! variable but the time a reproducible build is given, no network. The server's sandbox is around it all the same.

mod named;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use wasmplc_toolchain::build::wasm_tool::prepared_path;
use wasmtime::{Config, Engine, Linker, Module, Store};
use wasmtime_wasi::p1::{self, WasiP1Ctx};
use wasmtime_wasi::{FsPerms, I32Exit, WasiCtxBuilder};

/// The stack a tool's calls may take. LLVM's passes call each other deeply;
/// Wasmtime's own 512 KB is for small modules.
const MOST_STACK: usize = 16 << 20;

/// What a shell answers for a program that was aborted: a tool that broke,
/// as against one that refused what it was given.
const ABORTED: u8 = 134;

/// The engine that runs tools here, or makes their code for every CPU of the
/// kind `machine`.
fn engine(machine: Option<&str>) -> wasmtime::Result<Engine> {
    let mut config = Config::new();
    if let Some(machine) = machine {
        // Named, it takes nothing of the CPU this runs on.
        config.target(&format!("{machine}-unknown-linux-gnu"))?;
    }
    config.max_wasm_stack(MOST_STACK);
    // mpy-cross and wasm-opt throw, in Wasm 3.0's form.
    config.wasm_exceptions(true);
    // Not used here, and refused when it is the smaller one.
    config.async_stack_size(2 * MOST_STACK);
    Engine::new(&config)
}

/// Make `tool`'s machine code and keep it; what was kept of an earlier file
/// of this name goes.
fn prepare(engine: &Engine, tool: &Path) -> Result<(), String> {
    let why = |error: &dyn std::fmt::Display| format!("{}: {error}", tool.display());
    let kept = prepared_path(tool).map_err(|error| why(&error))?;
    let wasm = std::fs::read(tool).map_err(|error| why(&error))?;
    let code = engine
        .precompile_module(&wasm)
        .map_err(|error| why(&format!("{error:#}")))?;
    // Whole or not at all: a server may start a compile meanwhile.
    let unfinished = kept.with_extension("unfinished");
    std::fs::write(&unfinished, code)
        .and_then(|()| std::fs::rename(&unfinished, &kept))
        .map_err(|error| why(&error))?;
    drop_the_earlier(tool, &kept);
    Ok(())
}

/// Keep what is prepared of `tool` when it runs here; prepare it when not.
fn be_prepared(engine: &Engine, tool: &Path) -> Result<(), String> {
    let kept = prepared_path(tool).map_err(|error| format!("{}: {error}", tool.display()))?;
    match kept.is_file().then(|| as_kept(engine, &kept)) {
        Some(Ok(_)) => {
            drop_the_earlier(tool, &kept);
            return Ok(());
        }
        Some(Err(error)) => println!("{}: {error:#}", kept.display()),
        None => {}
    }
    println!(
        "preparing {} for this machine (it can take minutes on a small one)",
        tool.display()
    );
    prepare(engine, tool)
}

/// What was kept of an earlier file of this tool's name.
fn drop_the_earlier(tool: &Path, kept: &Path) {
    let (Some(folder), Some(name)) = (kept.parent(), tool.file_stem()) else {
        return;
    };
    let of_this_tool = format!("{}.", name.to_string_lossy());
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let is_an_earlier_one = entry
            .file_name()
            .to_str()
            .and_then(|name| name.strip_prefix(&of_this_tool)?.strip_suffix(".cwasm"))
            .is_some_and(|stamp| {
                stamp
                    .bytes()
                    .all(|b| b.is_ascii_digit() || b"-.".contains(&b))
            });
        if is_an_earlier_one && entry.path() != kept {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

fn as_kept(engine: &Engine, kept: &Path) -> wasmtime::Result<Module> {
    // SAFETY: the file is run as it is found. It is beside the tool, in
    // a folder only whoever installed the tool may write - who could as
    // well have replaced this program. Wasmtime refuses one of another
    // version of itself or for another CPU.
    unsafe { Module::deserialize_file(engine, kept) }
}

fn module(engine: &Engine, tool: &Path) -> Result<Module, String> {
    if let Some(kept) = prepared_path(tool).ok().filter(|kept| kept.is_file()) {
        match as_kept(engine, &kept) {
            Ok(module) => return Ok(module),
            Err(error) => eprintln!("wasmplc-wasm-tool: {}: {error:#}", kept.display()),
        }
    }
    eprintln!(
        "wasmplc-wasm-tool: {} is not prepared for this machine, which takes a while each time - \
         run `wasmplc-wasm-tool --prepare` on it once",
        tool.display()
    );
    Module::from_file(engine, tool).map_err(|error| format!("{}: {error:#}", tool.display()))
}

/// The absolute path an argument names: the whole of it, or what follows
/// `-I`, `-L` or an `=`.
fn path_in(argument: &str) -> Option<&Path> {
    let after_the_flag = ["-I", "-L"]
        .into_iter()
        .find_map(|flag| argument.strip_prefix(flag))
        .or_else(|| argument.split_once('=').map(|(_, value)| value));
    [Some(argument), after_the_flag]
        .into_iter()
        .flatten()
        .map(Path::new)
        .find(|path| path.is_absolute())
}

/// The folders a tool is given for the absolute paths among `arguments`: a
/// file's folder, and for a folder the one it is in - C sources include
/// `../header.h`. None inside another of them: a path with `..` in it is
/// looked for from the nearest one, and may not leave it.
fn folders_of(arguments: &[String]) -> BTreeSet<PathBuf> {
    let named: BTreeSet<PathBuf> = arguments
        .iter()
        .filter_map(|argument| path_in(argument))
        .filter_map(|path| {
            let folder = path.parent().filter(|folder| folder.is_dir())?;
            let is_the_root = folder.parent().is_none();
            Some(if is_the_root && path.is_dir() {
                path
            } else {
                folder
            })
        })
        .map(Path::to_path_buf)
        .collect();
    named
        .iter()
        .filter(|folder| {
            !folder
                .ancestors()
                .skip(1)
                .any(|above| named.contains(above))
        })
        .cloned()
        .collect()
}

/// Run `tool` to its end. `given` are folders it reads at a path of its own:
/// (that path, the folder here).
fn run(
    engine: &Engine,
    tool: &Path,
    arguments: &[String],
    given: &[(&str, PathBuf)],
) -> Result<u8, String> {
    let why = |error: wasmtime::Error| format!("{}: {error:#}", tool.display());
    let module = module(engine, tool)?;
    let mut wasi = WasiCtxBuilder::new();
    wasi.arg(tool.file_stem().unwrap_or_default().to_string_lossy())
        .args(arguments)
        .inherit_stdout()
        .inherit_stderr();
    if let Ok(time) = std::env::var("SOURCE_DATE_EPOCH") {
        wasi.env("SOURCE_DATE_EPOCH", time);
    }
    wasi.preopened_dir(".", ".", FsPerms::ReadWrite)
        .map_err(why)?;
    for folder in folders_of(arguments) {
        wasi.preopened_dir(&folder, folder.to_string_lossy(), FsPerms::ReadWrite)
            .map_err(why)?;
    }
    for (at, folder) in given {
        wasi.preopened_dir(folder, at, FsPerms::ReadOnly)
            .map_err(why)?;
    }
    let mut store: Store<WasiP1Ctx> = Store::new(engine, wasi.build_p1());
    let mut linker = Linker::new(engine);
    p1::add_to_linker_sync(&mut linker, |wasi| wasi).map_err(why)?;
    let instance = linker.instantiate(&mut store, &module).map_err(why)?;
    let start = instance
        .get_typed_func::<(), ()>(&mut store, "_start")
        .map_err(why)?;
    match start.call(&mut store, ()) {
        Ok(()) => Ok(0),
        Err(error) => match error.downcast_ref::<I32Exit>() {
            Some(exit) => Ok(u8::try_from(exit.0).unwrap_or(1)),
            None => {
                eprintln!("wasmplc-wasm-tool: {}: {error:?}", tool.display());
                Ok(ABORTED)
            }
        },
    }
}

fn answered(program: &str, arguments: Vec<String>) -> Result<u8, String> {
    let engine = engine(None).map_err(|error| format!("{error:#}"))?;
    if let Some(compiler) = named::compiler(program)? {
        return match compiler.asked(&arguments)? {
            named::Asked::Says(text) => {
                println!("{text}");
                Ok(0)
            }
            named::Asked::Runs(arguments) => {
                run(&engine, &compiler.wasm, arguments, &compiler.folders)
            }
        };
    }
    match arguments.split_first() {
        Some((first, tools)) if first == "--prepare" && !tools.is_empty() => {
            for tool in tools {
                prepare(&engine, Path::new(tool))?;
            }
            Ok(0)
        }
        Some((first, tools)) if first == "--be-prepared" && !tools.is_empty() => {
            // Each one, whatever came of the one before.
            let refused: Vec<String> = tools
                .iter()
                .filter_map(|tool| be_prepared(&engine, Path::new(tool)).err())
                .collect();
            refused
                .is_empty()
                .then_some(0)
                .ok_or_else(|| refused.join("; "))
        }
        Some((first, [machine, tools @ ..])) if first == "--prepare-for" && !tools.is_empty() => {
            let for_it = self::engine(Some(machine))
                .map_err(|error| format!("this program makes no code for {machine}: {error:#}"))?;
            for tool in tools {
                prepare(&for_it, Path::new(tool))?;
            }
            Ok(0)
        }
        Some((tool, arguments)) if !tool.starts_with('-') => {
            run(&engine, Path::new(tool), arguments, &[])
        }
        _ => Err("usage: wasmplc-wasm-tool TOOL.wasm [ARGUMENT...]\n       \
             wasmplc-wasm-tool --prepare TOOL.wasm...\n       \
             wasmplc-wasm-tool --prepare-for x86_64|aarch64 TOOL.wasm...\n       \
             wasmplc-wasm-tool --be-prepared TOOL.wasm..."
            .to_owned()),
    }
}

fn main() -> ExitCode {
    let mut arguments = std::env::args();
    let program = arguments.next().unwrap_or_default();
    let arguments = arguments.collect();
    // On a thread whose stack holds what a tool may take of it.
    let answer = std::thread::Builder::new()
        .stack_size(MOST_STACK + (4 << 20))
        .spawn(move || answered(&program, arguments))
        .map_err(|error| error.to_string())
        .and_then(|thread| {
            thread
                .join()
                .unwrap_or_else(|_| Err("it panicked".to_owned()))
        });
    match answer {
        Ok(code) => ExitCode::from(code),
        Err(why) => {
            eprintln!("wasmplc-wasm-tool: {why}");
            ExitCode::from(2)
        }
    }
}
