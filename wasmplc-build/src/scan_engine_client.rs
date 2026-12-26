//! The scan engine, driven from outside: started on a socket of its own,
//! talked to over its control socket, read through its shared memory
//! (wasmplc-runtime-linux/spec/scan-engine-protocol.md).
//!
//! plctest runs every program under test this way, and so do the
//! toolchain's own tests that check a built module on the real engine.
//!
//! WHY THE TOOLCHAIN HAS ITS OWN CLIENT. The scan engine's test suite has
//! one too (wasmplc-runtime-linux/scan_tests), and the tests used it. It is
//! not taken as a dependency, not even a dev-dependency: this library is
//! the `wasmplc-build` the server package ships, and the package is built
//! from this repository and core's module kit alone
//! (packaging/build-deb.sh). Cargo resolves every path dependency of every
//! workspace member for any build of the workspace, so a path into another
//! repository breaks the package build. The suite's client is a test
//! helper besides: it panics where this returns what went wrong. So the
//! little of it needed - start and stop an engine, connect, one request and
//! its answer, the seqlock read of the shared memory, a `write` entry - is
//! here, returning errors.
//!
//! # Public API
//!
//! - [`EngineOptions`] `{binary, dt_us, args, env, ready_within}`, with
//!   [`EngineOptions::new`]`(binary)` (`--dt-us 1000`, 5 s to bind).
//! - [`ScanEngine`]: `start(&EngineOptions) -> Result<ScanEngine,
//!   ScanEngineError>`, `socket() -> &Path`, `connect() ->
//!   io::Result<ControlClient>`, `poll() -> Option<ExitStatus>`,
//!   `output() -> String` (what it has said so far), `stop() -> String`
//!   (SIGTERM, SIGKILL after 2 s; everything it said). Dropped, it is
//!   stopped.
//! - [`ScanEngineError`]: why an engine did not start; `Display` is the
//!   message.
//! - [`ControlClient`]: `connect(path)` (and asks for the whole aux
//!   region), `connect_without_aux(path)`, `call(cmd, params: Value) ->
//!   io::Result<Value>` (params an object, or null for none),
//!   `aux_want(reader, offset, size)`.
//! - [`Regions`] `{pi, retain, aux, scan_count}` and `region(name)`;
//!   [`read_shm_consistent`]`(shm: &Value) -> io::Result<Regions>`.
//! - [`write_entry`]`(offset, data, region, bit) -> Value`: one entry of a
//!   `write` request. [`WHOLE_AUX`].

use std::ffi::OsString;
use std::fmt;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::unix::fs::FileExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{fence, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};

/// An `aux_want` size past any region: clipped to the region, all of it.
pub const WHOLE_AUX: u64 = 1 << 30;

/// How long a call waits for its answer.
const CALL_TIMEOUT: Duration = Duration::from_secs(5);

/// How long a connection waits for a socket that exists but is not
/// listened on yet.
const LISTEN_WITHIN: Duration = Duration::from_secs(2);

/// How long a stopped engine has between SIGTERM and SIGKILL, and its
/// output to end after it exited.
const STOP_WITHIN: Duration = Duration::from_secs(2);

// ---- the engine ------------------------------------------------------------------

/// How a scan engine is started.
#[derive(Clone, Debug)]
pub struct EngineOptions {
    /// The scan_engine binary.
    pub binary: PathBuf,
    /// `--dt-us <n>`; None passes none, and the engine's default stands.
    pub dt_us: Option<u64>,
    /// More arguments, after `--socket` and `--dt-us`.
    pub args: Vec<OsString>,
    /// Environment variables on top of this process's own - given to the
    /// engine's command, never set here: callers run in parallel threads.
    pub env: Vec<(OsString, OsString)>,
    /// How long the engine has to create its control socket.
    pub ready_within: Duration,
}

impl EngineOptions {
    /// `binary` with `--dt-us 1000` and 5 s to bind.
    pub fn new(binary: impl Into<PathBuf>) -> EngineOptions {
        EngineOptions {
            binary: binary.into(),
            dt_us: Some(1000),
            args: Vec::new(),
            env: Vec::new(),
            ready_within: Duration::from_secs(5),
        }
    }
}

/// Why an engine did not start: the message, as people read it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScanEngineError(pub String);

impl fmt::Display for ScanEngineError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for ScanEngineError {}

/// What the engine writes, stdout and stderr on one pipe, read as it comes
/// on a thread of its own and kept.
///
/// Unread, a pipe fills (64 KiB on Linux) and the engine's next write
/// blocks: an engine blocked mid-scan looks frozen to its own watchdog,
/// which ends it, and the caller sees only "closed the control
/// connection". Read, it never blocks on it, and a failure can show what
/// it said.
struct DrainedOutput {
    text: Arc<Mutex<Vec<u8>>>,
    reader: JoinHandle<()>,
}

impl DrainedOutput {
    fn new(mut pipe: io::PipeReader) -> DrainedOutput {
        let text = Arc::new(Mutex::new(Vec::new()));
        let kept = Arc::clone(&text);
        let reader = std::thread::spawn(move || {
            let mut chunk = [0u8; 8192];
            while let Ok(n) = pipe.read(&mut chunk) {
                if n == 0 {
                    break;
                }
                kept.lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .extend_from_slice(&chunk[..n]);
            }
        });
        DrainedOutput { text, reader }
    }

    /// Waits for the rest, once the engine has ended - at most `timeout`,
    /// as a child of its own may still hold the pipe.
    fn join(&self, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        while !self.reader.is_finished() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.text.lock().unwrap_or_else(|e| e.into_inner())).into_owned()
    }
}

/// A running scan engine on `<a temporary folder>/scan.sock`. Dropped, it
/// is stopped, and its folder removed.
pub struct ScanEngine {
    child: Child,
    socket: PathBuf,
    output: DrainedOutput,
    exit_status: Option<ExitStatus>,
    // Last: removed only once the engine has ended.
    _folder: tempfile::TempDir,
}

impl ScanEngine {
    /// Starts one and waits for its control socket. What it said is the
    /// error when it exits first.
    pub fn start(options: &EngineOptions) -> Result<ScanEngine, ScanEngineError> {
        let binary = &options.binary;
        let folder = tempfile::Builder::new()
            .prefix("scan-engine-")
            .tempdir()
            .map_err(|why| ScanEngineError(format!("a temporary folder: {why}")))?;
        let socket = folder.path().join("scan.sock");
        let mut command = Command::new(binary);
        command.arg("--socket").arg(&socket);
        if let Some(dt_us) = options.dt_us {
            command.arg("--dt-us").arg(dt_us.to_string());
        }
        let (reader, writer) =
            io::pipe().map_err(|why| ScanEngineError(format!("a pipe: {why}")))?;
        let second_writer = writer
            .try_clone()
            .map_err(|why| ScanEngineError(format!("a pipe: {why}")))?;
        command
            .args(&options.args)
            .envs(options.env.iter().map(|(k, v)| (k, v)))
            .stdin(Stdio::null())
            .stdout(second_writer)
            .stderr(writer);
        let child = command
            .spawn()
            .map_err(|why| ScanEngineError(format!("{} does not run: {why}", binary.display())))?;
        // The command holds the pipe's writing ends: dropped, the reader
        // sees the end of the output when the engine exits.
        drop(command);
        let mut engine = ScanEngine {
            child,
            socket,
            output: DrainedOutput::new(reader),
            exit_status: None,
            _folder: folder,
        };
        let deadline = Instant::now() + options.ready_within;
        while !engine.socket.exists() {
            if engine.poll().is_some() {
                let said = engine.stop();
                return Err(ScanEngineError(format!(
                    "scan_engine exited before it was ready:\n{said}"
                )));
            }
            if Instant::now() > deadline {
                engine.stop();
                return Err(ScanEngineError(
                    "scan_engine never created its control socket".into(),
                ));
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        Ok(engine)
    }

    /// The control socket.
    pub fn socket(&self) -> &Path {
        &self.socket
    }

    /// A control connection that wants the whole aux region.
    pub fn connect(&self) -> io::Result<ControlClient> {
        ControlClient::connect(&self.socket)
    }

    /// How it exited, once it has; None while it runs.
    pub fn poll(&mut self) -> Option<ExitStatus> {
        if self.exit_status.is_none() {
            self.exit_status = self.child.try_wait().ok().flatten();
        }
        self.exit_status
    }

    /// What it has said so far.
    pub fn output(&self) -> String {
        self.output.text()
    }

    /// Ends it - SIGTERM, its own orderly shutdown, then SIGKILL after 2 s
    /// - and returns everything it said.
    pub fn stop(&mut self) -> String {
        if self.poll().is_none() {
            // SAFETY: a plain kill(2) of the child this owns, still unreaped.
            unsafe {
                libc::kill(self.child.id() as libc::pid_t, libc::SIGTERM);
            }
            let deadline = Instant::now() + STOP_WITHIN;
            while self.poll().is_none() {
                if Instant::now() >= deadline {
                    let _ = self.child.kill();
                    self.exit_status = self.child.wait().ok();
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        self.output.join(STOP_WITHIN);
        self.output()
    }
}

impl Drop for ScanEngine {
    fn drop(&mut self) {
        self.stop();
    }
}

// ---- the control socket --------------------------------------------------------

/// One control-socket connection (scan-engine-protocol.md §1): JSON lines
/// over a Unix socket. The engine takes one at a time (and one more on the
/// read-only `<socket>.ro`).
pub struct ControlClient {
    stream: UnixStream,
    buffer: Vec<u8>,
    next_id: u64,
}

impl ControlClient {
    /// Connects, then asks for the whole aux region in shared memory: a
    /// caller that reads every symbol wants all of it, and the shared
    /// memory carries only what a reader names (§2 `aux_want`). It stands
    /// for the scan engine's life, whatever program is loaded.
    pub fn connect(path: &Path) -> io::Result<ControlClient> {
        let mut client = ControlClient::connect_without_aux(path)?;
        client.aux_want("tests", 0, WHOLE_AUX)?;
        Ok(client)
    }

    /// Connects, asking for nothing - a caller that names its own aux
    /// window. Waits up to 2 s for the engine to listen: it binds its
    /// socket - the file a start waits for - a moment before it listens
    /// on it, and a connection in that gap is refused.
    pub fn connect_without_aux(path: &Path) -> io::Result<ControlClient> {
        let deadline = Instant::now() + LISTEN_WITHIN;
        let stream = loop {
            match UnixStream::connect(path) {
                Ok(stream) => break stream,
                Err(why)
                    if matches!(
                        why.kind(),
                        io::ErrorKind::ConnectionRefused | io::ErrorKind::NotFound
                    ) && Instant::now() < deadline =>
                {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(why) => return Err(why),
            }
        };
        stream.set_read_timeout(Some(CALL_TIMEOUT))?;
        stream.set_write_timeout(Some(CALL_TIMEOUT))?;
        Ok(ControlClient {
            stream,
            buffer: Vec::new(),
            next_id: 0,
        })
    }

    /// `aux_want`: the part of the aux region `reader` wants in shared
    /// memory.
    pub fn aux_want(&mut self, reader: &str, offset: u64, size: u64) -> io::Result<Value> {
        self.call(
            "aux_want",
            json!({"reader": reader, "offset": offset, "size": size}),
        )
    }

    /// One request and its answer, whatever its `ok` says. `params` is a
    /// JSON object, or null for none.
    pub fn call(&mut self, cmd: &str, params: Value) -> io::Result<Value> {
        self.next_id += 1;
        let mut request = Map::new();
        request.insert("id".into(), json!(self.next_id));
        request.insert("cmd".into(), json!(cmd));
        match params {
            Value::Object(params) => request.extend(params),
            Value::Null => {}
            other => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("the parameters of `{cmd}` are an object, not {other}"),
                ))
            }
        }
        let mut line = serde_json::to_vec(&Value::Object(request))?;
        line.push(b'\n');
        self.stream.write_all(&line)?;
        let answer = self.read_line()?;
        serde_json::from_slice(&answer)
            .map_err(|why| io::Error::new(io::ErrorKind::InvalidData, why))
    }

    /// The next line the engine sends, without its newline.
    fn read_line(&mut self) -> io::Result<Vec<u8>> {
        loop {
            if let Some(end) = self.buffer.iter().position(|&b| b == b'\n') {
                let rest = self.buffer.split_off(end + 1);
                let mut line = std::mem::replace(&mut self.buffer, rest);
                line.pop();
                return Ok(line);
            }
            let mut chunk = [0u8; 65536];
            let n = self.stream.read(&mut chunk)?;
            if n == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::ConnectionAborted,
                    "scan_engine closed the control connection",
                ));
            }
            self.buffer.extend_from_slice(&chunk[..n]);
        }
    }
}

/// One entry of a `write` request: `data` at `offset` of `region`, at
/// `bit` of its byte when it is a bit (a byte-wide write would clobber its
/// seven siblings).
pub fn write_entry(offset: u64, data: &[u8], region: &str, bit: Option<u8>) -> Value {
    let hex: String = data.iter().map(|b| format!("{b:02x}")).collect();
    let mut entry = json!({"region": region, "offset": offset, "size": data.len(), "bytes": hex});
    if let Some(bit) = bit {
        entry["bit"] = json!(bit);
    }
    entry
}

// ---- the shared memory ---------------------------------------------------------

/// One consistent read of the scan engine's shared memory (§3): the three
/// regions, and the scan count. `aux` is the window from its start: the
/// whole region, for a client that asked for it ([`ControlClient::connect`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Regions {
    pub pi: Vec<u8>,
    pub retain: Vec<u8>,
    pub aux: Vec<u8>,
    pub scan_count: u32,
}

impl Regions {
    /// A region by its name in a symbol's flags: `retain`, `aux`, else the
    /// process image.
    pub fn region(&self, name: &str) -> &[u8] {
        match name {
            "retain" => &self.retain,
            "aux" => &self.aux,
            _ => &self.pi,
        }
    }
}

/// The header, version 2 (`<IIQIIIIIBB2xII`): magic, version, seq(u64),
/// scan_count, status_word, pi_size, retain_size, aux_size, state,
/// active_slot, pad, aux_win_off, aux_win_len.
const SHM_HEADER_BYTES: usize = 48;

/// How long a read may keep meeting a writer before it says the seqlock is
/// stuck (the Python retried for ever).
const STABLE_WITHIN: Duration = Duration::from_secs(5);

/// One seqlock-consistent read of the mirror a `status` answer's `shm`
/// object describes: retried until the sequence number is even and
/// unchanged across the read. Read with positioned reads of the shared
/// memory's file - the same pages the engine writes - so no mapping and no
/// unsafe code is needed.
pub fn read_shm_consistent(shm: &Value) -> io::Result<Regions> {
    let name = shm.get("name").and_then(Value::as_str).unwrap_or("");
    let at = |key: &str| shm.get(key).and_then(Value::as_u64).unwrap_or(0);
    let path = Path::new("/dev/shm").join(name.trim_start_matches('/'));
    let said = |why: io::Error| io::Error::new(why.kind(), format!("{}: {why}", path.display()));
    let file = File::open(&path).map_err(said)?;
    let read = |offset: u64, size: usize| -> io::Result<Vec<u8>> {
        let mut out = vec![0u8; size];
        file.read_exact_at(&mut out, offset).map_err(said)?;
        Ok(out)
    };
    let u32_in = |header: &[u8], at: usize| {
        u32::from_le_bytes(header[at..at + 4].try_into().expect("4 bytes"))
    };
    let seq_now =
        || -> io::Result<u64> { Ok(u64::from_le_bytes(read(8, 8)?.try_into().expect("8 bytes"))) };
    let deadline = Instant::now() + STABLE_WITHIN;
    loop {
        if Instant::now() > deadline {
            return Err(io::Error::other(
                "the shared memory never read stable (seqlock stuck?)",
            ));
        }
        let header = read(0, SHM_HEADER_BYTES)?;
        let first = u64::from_le_bytes(header[8..16].try_into().expect("8 bytes"));
        fence(Ordering::Acquire);
        if first & 1 == 1 {
            std::hint::spin_loop();
            continue; // writer in progress
        }
        let regions = Regions {
            scan_count: u32_in(&header, 16),
            pi: read(at("pi_offset"), u32_in(&header, 24) as usize)?,
            retain: read(at("retain_offset"), u32_in(&header, 28) as usize)?,
            // Only the window is current (§3, aux_want): the bytes from
            // aux_win_off on.
            aux: read(
                at("aux_offset") + u64::from(u32_in(&header, 40)),
                u32_in(&header, 44) as usize,
            )?,
        };
        fence(Ordering::Acquire);
        if seq_now()? == first {
            return Ok(regions);
        }
        // writer ran concurrently; retry
    }
}
