//! What build.py had from Python itself and its standard library, as it
//! behaved there, so that what the Rust build writes - paths in messages,
//! the order of its output, its error texts - is what the Python wrote:
//!
//! - `pathlib`: [`pure_path`] (`str(Path(text))`), [`file_name`],
//!   [`stem`], [`suffix`], [`with_suffix`], [`resolve`];
//! - `print()` and `sys.exit()`: [`print`], [`print_flush`], [`eprint`],
//!   [`flush_stdout`], [`Exit`] - stdout is block-buffered when it is not
//!   a terminal, as Python's is, so the lines of a child process that
//!   writes to the same stdout land where they landed under Python;
//! - `subprocess.run(..., capture_output=True, text=True,
//!   errors="replace")`: [`run_captured`];
//! - `OSError`'s and `UnicodeDecodeError`'s texts: [`os_error_text`],
//!   [`decode_utf8`], and `Path.read_text()`: [`read_text`].

use std::ffi::OsStr;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use wasmplc_modkit::process::{Command, ExitStatus};

use wasmplc_modkit::python_text::str_repr;

// ---- sys.exit --------------------------------------------------------------

/// How the build ends early: `sys.exit(message)` (code 1, the message on
/// stderr), argparse's exit 2, or an exception the Python did not catch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Exit {
    pub code: i32,
    /// Written to stderr, with a newline, before the process ends.
    pub message: Option<String>,
}

impl Exit {
    /// `sys.exit(message)`.
    pub fn message(message: impl Into<String>) -> Self {
        Exit {
            code: 1,
            message: Some(message.into()),
        }
    }

    /// An exception the Python let through: it ended the build with a
    /// traceback and exit 1. The traceback's frames were the Python's own
    /// files and lines; its last line, `{type}: {message}`, is what is
    /// kept.
    pub fn uncaught(type_name: &str, message: impl std::fmt::Display) -> Self {
        let message = message.to_string();
        Exit::message(if message.is_empty() {
            type_name.to_owned()
        } else {
            format!("{type_name}: {message}")
        })
    }

    /// `sys.exit(code)` with no message.
    pub fn code(code: i32) -> Self {
        Exit {
            code,
            message: None,
        }
    }
}

// ---- print -----------------------------------------------------------------

/// stdout, written a line at a time. Python block-buffered a pipe, and
/// the server ran it with PYTHONUNBUFFERED=1 so that a build's lines
/// arrived as they happened and in the order they were said; the server
/// is the one reader of a build's output, so every line is written as it
/// is printed, as that setting made it, whatever stdout is.
struct BufferedStdout {
    pending: Mutex<Vec<u8>>,
    line_buffered: bool,
}

/// Python's buffer size: past it, the buffer is written out.
const STDOUT_BUFFER_BYTES: usize = 8192;

static STDOUT: LazyLock<BufferedStdout> = LazyLock::new(|| BufferedStdout {
    pending: Mutex::new(Vec::new()),
    line_buffered: true,
});

fn write_stdout(text: &str, flush: bool) {
    let mut pending = STDOUT.pending.lock().unwrap_or_else(|e| e.into_inner());
    pending.extend_from_slice(text.as_bytes());
    pending.push(b'\n');
    if flush || STDOUT.line_buffered || pending.len() >= STDOUT_BUFFER_BYTES {
        let mut out = std::io::stdout().lock();
        let _ = out.write_all(&pending);
        let _ = out.flush();
        pending.clear();
    }
}

/// `print(text)`: kept until stdout is flushed, when stdout is not a
/// terminal.
pub fn print(text: &str) {
    write_stdout(text, false);
}

/// `print(text, flush=True)`.
pub fn print_flush(text: &str) {
    write_stdout(text, true);
}

/// What Python does with its stdout at exit: writes what it holds.
pub fn flush_stdout() {
    let mut pending = STDOUT.pending.lock().unwrap_or_else(|e| e.into_inner());
    let mut out = std::io::stdout().lock();
    let _ = out.write_all(&pending);
    let _ = out.flush();
    pending.clear();
}

/// `print(text, file=sys.stderr)`: Python's stderr writes each line as it
/// comes.
pub fn eprint(text: &str) {
    let mut err = std::io::stderr().lock();
    let _ = err.write_all(text.as_bytes());
    let _ = err.write_all(b"\n");
    let _ = err.flush();
}

// ---- pathlib ---------------------------------------------------------------

/// `str(Path(text))`: repeated slashes as one, `.` parts dropped, no
/// trailing slash; a leading `//` (exactly two) kept, as POSIX allows; an
/// empty path is `.`.
pub fn pure_path(text: &str) -> String {
    let root = if text.starts_with("//") && !text.starts_with("///") {
        "//"
    } else if text.starts_with('/') {
        "/"
    } else {
        ""
    };
    let parts: Vec<&str> = text
        .split('/')
        .filter(|p| !p.is_empty() && *p != ".")
        .collect();
    let joined = format!("{root}{}", parts.join("/"));
    if joined.is_empty() {
        ".".to_owned()
    } else {
        joined
    }
}

/// [`pure_path`] as a `PathBuf`.
pub fn pure_path_buf(text: &str) -> PathBuf {
    PathBuf::from(pure_path(text))
}

/// `Path.name`.
pub fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// pathlib's split of a name into stem and suffix: the suffix is from the
/// last dot, if that dot is neither the first nor the last character.
fn split_suffix(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(i) if i > 0 && i < name.len() - 1 => (&name[..i], &name[i..]),
        _ => (name, ""),
    }
}

/// `Path.stem`.
pub fn stem(path: &Path) -> String {
    let name = file_name(path);
    split_suffix(&name).0.to_owned()
}

/// `Path.suffix`.
pub fn suffix(path: &Path) -> String {
    let name = file_name(path);
    split_suffix(&name).1.to_owned()
}

/// `Path.with_suffix(new_suffix)`.
pub fn with_suffix(path: &Path, new_suffix: &str) -> PathBuf {
    let name = file_name(path);
    let stem = split_suffix(&name).0;
    path.with_file_name(format!("{stem}{new_suffix}"))
}

/// `str(path)`.
pub fn path_text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// `Path.resolve()` (`os.path.realpath`, not strict): absolute, every
/// symbolic link that exists followed, `..` taken after the link before
/// it, and the part that does not exist kept as written.
pub fn resolve(path: &Path) -> PathBuf {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().unwrap_or_default().join(path)
    };
    let mut resolved = PathBuf::from("/");
    let mut links_followed = 0;
    let mut pending: Vec<std::ffi::OsString> = absolute
        .components()
        .filter_map(|c| match c {
            Component::Normal(part) => Some(part.to_os_string()),
            Component::ParentDir => Some("..".into()),
            _ => None,
        })
        .collect();
    pending.reverse();
    while let Some(part) = pending.pop() {
        if part == ".." {
            resolved.pop();
            continue;
        }
        let candidate = resolved.join(&part);
        match std::fs::read_link(&candidate) {
            Ok(target) if links_followed < 40 => {
                links_followed += 1;
                if target.is_absolute() {
                    resolved = PathBuf::from("/");
                }
                let mut parts: Vec<std::ffi::OsString> = target
                    .components()
                    .filter_map(|c| match c {
                        Component::Normal(p) => Some(p.to_os_string()),
                        Component::ParentDir => Some("..".into()),
                        _ => None,
                    })
                    .collect();
                parts.reverse();
                pending.extend(parts);
            }
            _ => resolved = candidate,
        }
    }
    resolved
}

// ---- errors as Python wrote them -------------------------------------------

/// `str(OSError)` for a file: `[Errno 2] No such file or directory:
/// 'path'`.
pub fn os_error_text(error: &std::io::Error, path: &Path) -> String {
    match error.raw_os_error() {
        Some(code) => {
            let full = error.to_string();
            let strerror = full
                .strip_suffix(&format!(" (os error {code})"))
                .unwrap_or(&full)
                .to_owned();
            format!("[Errno {code}] {strerror}: {}", str_repr(&path_text(path)))
        }
        None => error.to_string(),
    }
}

/// `bytes.decode("utf-8")`, and `str(UnicodeDecodeError)` where it fails:
/// `'utf-8' codec can't decode byte 0xff in position 3: invalid start
/// byte`.
pub fn decode_utf8(bytes: Vec<u8>) -> Result<String, String> {
    match String::from_utf8(bytes) {
        Ok(text) => Ok(text),
        Err(error) => {
            let bytes = error.as_bytes();
            let at = error.utf8_error().valid_up_to();
            let first = bytes[at];
            let message = match error.utf8_error().error_len() {
                None => {
                    let end = bytes.len() - 1;
                    if end == at {
                        format!("can't decode byte 0x{first:02x} in position {at}: unexpected end of data")
                    } else {
                        format!("can't decode bytes in position {at}-{end}: unexpected end of data")
                    }
                }
                Some(_) => {
                    let is_start = matches!(first, 0xC2..=0xF4);
                    format!(
                        "can't decode byte 0x{first:02x} in position {at}: {}",
                        if is_start {
                            "invalid continuation byte"
                        } else {
                            "invalid start byte"
                        }
                    )
                }
            };
            Err(format!("'utf-8' codec {message}"))
        }
    }
}

/// Universal newlines: `\r\n` and a lone `\r` read as `\n`.
pub fn universal_newlines(text: String) -> String {
    if text.contains('\r') {
        text.replace("\r\n", "\n").replace('\r', "\n")
    } else {
        text
    }
}

/// Why `Path.read_text()` failed: the OSError or the UnicodeDecodeError
/// (a ValueError), as Python said each.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReadTextError {
    /// The message, and the OSError's class.
    Os(String, &'static str),
    Decode(String),
}

impl ReadTextError {
    /// The exception's class, for a traceback's last line.
    pub fn type_name(&self) -> &'static str {
        match self {
            ReadTextError::Os(_, class) => class,
            ReadTextError::Decode(_) => "UnicodeDecodeError",
        }
    }
}

impl std::fmt::Display for ReadTextError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ReadTextError::Os(text, _) | ReadTextError::Decode(text) => f.write_str(text),
        }
    }
}

/// `Path.read_text()`: UTF-8, strict, universal newlines.
pub fn read_text(path: &Path) -> Result<String, ReadTextError> {
    let bytes = std::fs::read(path)
        .map_err(|e| ReadTextError::Os(os_error_text(&e, path), os_error_class(&e)))?;
    decode_utf8(bytes)
        .map(universal_newlines)
        .map_err(ReadTextError::Decode)
}

/// `Path.read_text(errors="replace")`.
pub fn read_text_lossy(path: &Path) -> std::io::Result<String> {
    let bytes = std::fs::read(path)?;
    Ok(universal_newlines(
        String::from_utf8_lossy(&bytes).into_owned(),
    ))
}

/// `Path.read_text()` where the Python caught nothing: a failure is the
/// traceback's last line.
pub fn read_text_or_traceback(path: &Path) -> Result<String, Exit> {
    read_text(path).map_err(|e| Exit::uncaught(e.type_name(), e))
}

// ---- subprocess ------------------------------------------------------------

/// What `subprocess.run(..., capture_output=True, text=True,
/// errors="replace")` gave back.
#[derive(Clone, Debug, Default)]
pub struct Captured {
    /// None when the child was killed by a signal (Python's negative
    /// return code is kept as `signal`).
    pub returncode: i32,
    pub stdout: String,
    pub stderr: String,
}

/// Runs a command to its end with its output captured as text: invalid
/// UTF-8 replaced, universal newlines. An error is the OSError of a
/// command that could not start.
pub fn run_captured<S: AsRef<OsStr>>(
    program: &OsStr,
    args: &[S],
    cwd: Option<&Path>,
) -> std::io::Result<Captured> {
    let mut command = Command::new(program);
    command.args(args);
    if let Some(dir) = cwd {
        command.current_dir(dir);
    }
    let output = command.output()?;
    Ok(Captured {
        returncode: return_code(&output.status),
        stdout: universal_newlines(String::from_utf8_lossy(&output.stdout).into_owned()),
        stderr: universal_newlines(String::from_utf8_lossy(&output.stderr).into_owned()),
    })
}

/// Python's `returncode`: the exit code, or minus the signal.
pub fn return_code(status: &ExitStatus) -> i32 {
    status
        .code()
        .unwrap_or_else(|| -status.signal().unwrap_or(0))
}

/// `repr(list_of_str)` of a command, as CalledProcessError says it.
pub fn command_repr<S: AsRef<OsStr>>(argv: &[S]) -> String {
    let parts: Vec<String> = argv
        .iter()
        .map(|a| str_repr(&a.as_ref().to_string_lossy()))
        .collect();
    format!("[{}]", parts.join(", "))
}

/// `subprocess.run(argv, check=True)`: the child's output is the build's
/// own; a failure is the CalledProcessError traceback.
pub fn run_checked<S: AsRef<OsStr>>(argv: &[S], cwd: Option<&Path>) -> Result<(), Exit> {
    let mut command = Command::new(argv[0].as_ref());
    command.args(&argv[1..]);
    if let Some(dir) = cwd {
        command.current_dir(dir);
    }
    match command.status() {
        Ok(status) if status.success() => Ok(()),
        Ok(status) => {
            let code = return_code(&status);
            let how = if code < 0 {
                format!("died with <Signals.{}: {}>.", signal_name(-code), -code)
            } else {
                format!("returned non-zero exit status {code}.")
            };
            Err(Exit::uncaught(
                "subprocess.CalledProcessError",
                format!("Command {} {how}", command_repr(argv)),
            ))
        }
        Err(e) => Err(Exit::uncaught(
            os_error_class(&e),
            os_error_text(&e, Path::new(&*argv[0].as_ref().to_string_lossy())),
        )),
    }
}

/// The OSError subclass Python raises for an errno.
pub fn os_error_class(error: &std::io::Error) -> &'static str {
    match error.kind() {
        std::io::ErrorKind::NotFound => "FileNotFoundError",
        std::io::ErrorKind::PermissionDenied => "PermissionError",
        std::io::ErrorKind::IsADirectory => "IsADirectoryError",
        _ => "OSError",
    }
}

fn signal_name(signal: i32) -> &'static str {
    match signal {
        2 => "SIGINT",
        6 => "SIGABRT",
        9 => "SIGKILL",
        11 => "SIGSEGV",
        15 => "SIGTERM",
        _ => "SIG?",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pure_path_is_str_of_path() {
        assert_eq!(pure_path("./a//b/"), "a/b");
        assert_eq!(pure_path(""), ".");
        assert_eq!(pure_path("."), ".");
        assert_eq!(pure_path("//x"), "//x");
        assert_eq!(pure_path("///x"), "/x");
        assert_eq!(pure_path("a/./b/../c"), "a/b/../c");
    }

    #[test]
    fn suffixes_are_pathlib_s() {
        assert_eq!(stem(Path::new("a/x.tar.gz")), "x.tar");
        assert_eq!(suffix(Path::new("a/.hidden")), "");
        assert_eq!(stem(Path::new("a/x.")), "x.");
        assert_eq!(
            with_suffix(Path::new("o/out.wasm"), ".aot"),
            PathBuf::from("o/out.aot")
        );
        assert_eq!(
            with_suffix(Path::new("o/out"), ".aot"),
            PathBuf::from("o/out.aot")
        );
    }

    #[test]
    fn decode_errors_are_python_s() {
        assert_eq!(
            decode_utf8(b"ab\xffc".to_vec()).unwrap_err(),
            "'utf-8' codec can't decode byte 0xff in position 2: invalid start byte"
        );
        assert_eq!(
            decode_utf8(b"ab\xc3x".to_vec()).unwrap_err(),
            "'utf-8' codec can't decode byte 0xc3 in position 2: invalid continuation byte"
        );
        assert_eq!(
            decode_utf8(b"ab\xe2\x82".to_vec()).unwrap_err(),
            "'utf-8' codec can't decode bytes in position 2-3: unexpected end of data"
        );
    }

    #[test]
    fn os_errors_are_python_s() {
        let e = std::fs::read("/nonexistent/x").unwrap_err();
        assert_eq!(
            os_error_text(&e, Path::new("/nonexistent/x")),
            "[Errno 2] No such file or directory: '/nonexistent/x'"
        );
    }
}
