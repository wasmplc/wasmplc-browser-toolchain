//! process - running another program, here and in the browser.
//!
//! The toolchain runs zig, iecf, mpy-cross and wasm-opt. On a machine that
//! is [`std::process::Command`]. Built for WASI (wasm32-wasip1, the
//! toolchain in the browser: wasmplc-toolchain) there are no
//! processes: the host runs the program instead - the WebAssembly build of
//! the same tool, on the same files - through one import,
//! `wasmplc_host.run`. Its request and answer are JSON:
//!
//! - request: `{"argv": [...], "cwd": "/dir" | null, "env": {"NAME": "value"
//!   | null}, "capture": true | false}` - an env value null is a variable
//!   removed; capture is false for `status()`, whose output this program
//!   then writes as its own;
//! - answer: `{"code": 0, "stdout": "...", "stderr": "..."}`, or
//!   `{"error": "..."}` for a program the host does not have (the
//!   `NotFound` a missing binary is here).
//!
//! `wasmplc_host.run(request, request_len) -> answer_len` runs it; the
//! answer is then copied into memory the guest gives,
//! `wasmplc_host.answer(at)`.
//!
//! Only what the toolchain uses: arguments, a working directory, variables,
//! the output whole or left to the terminal. stdin is always the
//! terminal's (natively) or empty (WASI).
//!
//! - `pub struct Command` - `new`, `arg`, `args`, `current_dir`, `env`,
//!   `envs`, `env_remove`, `output`, `status`
//! - `pub struct Output { status, stdout, stderr }`
//! - `pub struct ExitStatus` - `success`, `code`, `signal`

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

/// How a program ended: its exit code, or the signal that ended it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExitStatus {
    code: Option<i32>,
    signal: Option<i32>,
}

impl ExitStatus {
    pub fn success(&self) -> bool {
        self.code == Some(0)
    }
    pub fn code(&self) -> Option<i32> {
        self.code
    }
    pub fn signal(&self) -> Option<i32> {
        self.signal
    }
}

impl From<std::process::ExitStatus> for ExitStatus {
    fn from(status: std::process::ExitStatus) -> Self {
        #[cfg(unix)]
        let signal = std::os::unix::process::ExitStatusExt::signal(&status);
        #[cfg(not(unix))]
        let signal = None;
        ExitStatus {
            code: status.code(),
            signal,
        }
    }
}

/// A program's end and everything it wrote.
#[derive(Clone, Debug)]
pub struct Output {
    pub status: ExitStatus,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

/// A program to run: [`std::process::Command`]'s builder, the part the
/// toolchain uses.
#[derive(Clone, Debug)]
pub struct Command {
    program: OsString,
    args: Vec<OsString>,
    cwd: Option<PathBuf>,
    env: Vec<(OsString, Option<OsString>)>,
}

impl Command {
    pub fn new<S: AsRef<OsStr>>(program: S) -> Self {
        Command {
            program: program.as_ref().to_owned(),
            args: Vec::new(),
            cwd: None,
            env: Vec::new(),
        }
    }
    pub fn arg<S: AsRef<OsStr>>(&mut self, arg: S) -> &mut Self {
        self.args.push(arg.as_ref().to_owned());
        self
    }
    pub fn args<I: IntoIterator<Item = S>, S: AsRef<OsStr>>(&mut self, args: I) -> &mut Self {
        self.args
            .extend(args.into_iter().map(|a| a.as_ref().to_owned()));
        self
    }
    pub fn current_dir<P: AsRef<Path>>(&mut self, dir: P) -> &mut Self {
        self.cwd = Some(dir.as_ref().to_owned());
        self
    }
    pub fn env<K: AsRef<OsStr>, V: AsRef<OsStr>>(&mut self, key: K, value: V) -> &mut Self {
        self.env
            .push((key.as_ref().to_owned(), Some(value.as_ref().to_owned())));
        self
    }
    pub fn envs<I, K, V>(&mut self, vars: I) -> &mut Self
    where
        I: IntoIterator<Item = (K, V)>,
        K: AsRef<OsStr>,
        V: AsRef<OsStr>,
    {
        for (k, v) in vars {
            self.env(k, v);
        }
        self
    }
    pub fn env_remove<K: AsRef<OsStr>>(&mut self, key: K) -> &mut Self {
        self.env.push((key.as_ref().to_owned(), None));
        self
    }

    /// Run it to its end, its output captured.
    pub fn output(&mut self) -> std::io::Result<Output> {
        self.run(true)
    }

    /// Run it to its end, writing to this program's stdout and stderr.
    pub fn status(&mut self) -> std::io::Result<ExitStatus> {
        self.run(false).map(|o| o.status)
    }

    #[cfg(not(target_os = "wasi"))]
    fn run(&mut self, capture: bool) -> std::io::Result<Output> {
        let mut command = std::process::Command::new(&self.program);
        command.args(&self.args).stdin(std::process::Stdio::inherit());
        if let Some(dir) = &self.cwd {
            command.current_dir(dir);
        }
        for (k, v) in &self.env {
            match v {
                Some(v) => command.env(k, v),
                None => command.env_remove(k),
            };
        }
        if capture {
            let o = command.output()?;
            Ok(Output {
                status: o.status.into(),
                stdout: o.stdout,
                stderr: o.stderr,
            })
        } else {
            Ok(Output {
                status: command.status()?.into(),
                stdout: Vec::new(),
                stderr: Vec::new(),
            })
        }
    }

    #[cfg(target_os = "wasi")]
    fn run(&mut self, capture: bool) -> std::io::Result<Output> {
        use serde_json::{json, Map, Value};
        let text = |s: &OsStr| Value::from(s.to_string_lossy().into_owned());
        let mut env = Map::new();
        for (k, v) in &self.env {
            env.insert(
                k.to_string_lossy().into_owned(),
                v.as_deref().map_or(Value::Null, text),
            );
        }
        let request = json!({
            "argv": std::iter::once(&self.program).chain(&self.args).map(|a| text(a)).collect::<Vec<_>>(),
            "cwd": self.cwd.as_deref().map_or(Value::Null, |d| text(d.as_os_str())),
            "env": env,
            "capture": capture,
        })
        .to_string();
        let answer = host::run(request.as_bytes());
        let answer: Value = serde_json::from_slice(&answer)
            .map_err(|e| std::io::Error::other(format!("the host's answer: {e}")))?;
        if let Some(error) = answer.get("error") {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                error.as_str().unwrap_or("not found").to_owned(),
            ));
        }
        let bytes = |name: &str| {
            answer
                .get(name)
                .and_then(Value::as_str)
                .unwrap_or("")
                .as_bytes()
                .to_vec()
        };
        let status = ExitStatus {
            code: Some(answer.get("code").and_then(Value::as_i64).unwrap_or(1) as i32),
            signal: None,
        };
        if !capture {
            // What it wrote is this program's output, as on a terminal.
            use std::io::Write;
            let _ = std::io::stdout().write_all(&bytes("stdout"));
            let _ = std::io::stderr().write_all(&bytes("stderr"));
            return Ok(Output {
                status,
                stdout: Vec::new(),
                stderr: Vec::new(),
            });
        }
        Ok(Output {
            status,
            stdout: bytes("stdout"),
            stderr: bytes("stderr"),
        })
    }
}

#[cfg(target_os = "wasi")]
mod host {
    #[link(wasm_import_module = "wasmplc_host")]
    extern "C" {
        #[link_name = "run"]
        fn host_run(request: *const u8, len: usize) -> usize;
        fn answer(at: *mut u8);
    }

    pub fn run(request: &[u8]) -> Vec<u8> {
        // SAFETY: the host reads `request` and writes exactly the answer's
        // length, which it returned, at `answer`.
        unsafe {
            let len = host_run(request.as_ptr(), request.len());
            let mut buf = vec![0u8; len];
            answer(buf.as_mut_ptr());
            buf
        }
    }
}
