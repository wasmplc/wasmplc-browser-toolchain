"""plctest.py - "pytest for your PLC program" (spec/languages.md §8.1).

Runs a built WasmPLC program headlessly and lets a test drive it:

    from plctest import PlcProgram

    def test_seal_in_latch():
        with PlcProgram.build("motor.st") as plc:
            plc["start"] = True
            plc.tick()
            assert plc["motor"] is True

            plc["start"] = False          # momentary button released
            plc.tick()
            assert plc["motor"] is True   # the latch holds

            plc["halt"] = True
            plc.tick()
            assert plc["motor"] is False

WHICH RUNTIME, AND WHY IT MATTERS
---------------------------------
spec/languages.md §8 sketched this as "WAMR's Python bindings, or any
wasm runtime". It is built on **scan_engine** instead - the real controller
binary, driven over its control socket (wasmplc-runtime-linux/spec/scan-engine-protocol.md) -
because a test is only worth as much as the thing it runs against. Using
the actual runtime means CI exercises the same wasm engine, the same ABI,
the same process image and the same task scheduler the device will, with
no second implementation to drift out of sync. It also costs no new
dependency: scan_engine is already built, and the browser simulator (the
other half of §8) already proves the artifact is portable.

TIMING IS A ONE-WAY INSTRUMENT
------------------------------
`timing()` and the two assertions below read the runtime's own scan-time
distribution (`wasmplc-runtime-linux/spec/scan-engine-protocol.md` §3b), which is real: the same
histogram the device collects, from the same scans.

But a test drives the program with `step`, which executes scans
synchronously on the control thread - back to back, with a warm cache, no
real-time pacing and no I/O interleaved. Those are conditions kinder than
production. So the numbers here are OPTIMISTIC, and that makes the
instrument one-way:

  * A FAILURE IS CONCLUSIVE. A scan that does not fit its period even
    under ideal conditions will not fit on a device.
  * A PASS PROVES NOTHING ABOUT THE TARGET. Never report it as "this
    program meets its deadline"; only a measurement on the device does
    that.

Jitter is deliberately NOT exposed: nothing is tick-driven under `step`,
so lateness there is undefined rather than merely unmeasured.

TIME IS COUNTED IN TASK TICKS
-----------------------------
`tick()` advances exactly one execution of the program - not one scan
cycle. That distinction is the most common way a PLC test goes quietly
wrong: the scan engine runs a 1ms cycle while a task may run every 10ms, so
"step 1" often executes nothing at all, and "step 30" may execute two or
three times depending on where the accumulator happens to sit. This
module reads the real task interval out of the loaded module and does the
conversion, so a test says what it means.

BUILDS RUN `wasmplc-build`
--------------------------
The toolchain is Rust now: a source is built by running the `wasmplc-build`
binary (the Python toolchain's build.py before it, with the same
subcommands and flags). It is found
as `build_binary()` says: `$WASMPLC_BUILD_BIN`, else the checkout's own
`target/release/wasmplc-build` (`cargo build --release` in wasmplc-server),
else `wasmplc-build` on PATH. No toolchain module is imported: the Python
toolchain is gone.

BUILT PROGRAMS ARE KEPT between runs, in `$XDG_CACHE_HOME/wasmplc/plctest`
(else `~/.cache/wasmplc/plctest`) - the folder the Rust plctest keeps them
in - one folder for each key; a build not used for a week is removed by the
next new one.
"""
from __future__ import annotations

import json
import os
import struct
import subprocess
import sys
import tempfile
import time
from datetime import date, datetime, timedelta
from pathlib import Path
from typing import Any

TOOLCHAIN_DIR = Path(__file__).resolve().parent
REPO_ROOT = TOOLCHAIN_DIR.parent.parent   # the checkout: the toolchain is in wasmplc-server/
DEFAULT_SCAN_ENGINE = REPO_ROOT / "wasmplc-runtime-linux" / "scan_engine"

sys.path.insert(0, str(REPO_ROOT / "wasmplc-runtime-linux" / "tests"))
from protocol import Client, read_shm_consistent  # noqa: E402

#: The checkout's own release build of the toolchain (the cargo workspace
#: is the repository the toolchain is in).
CHECKOUT_BUILD_BIN = TOOLCHAIN_DIR.parent / "target" / "release" / "wasmplc-build"


# -- graphical documents, built without a browser ------------------------------
#
# What wasmplc-toolchain/wasmplc-build/graphical.py was, kept here so this file imports no
# toolchain module (the Python toolchain is gone; wasmplc-build's
# graphical.rs is the same in Rust). The graph->ST generator for `.sfc`/
# `.fbd`/`.ld` - and the block reader for `.lblk` (spec/blockly.md) - is
# TypeScript and lives in the Workbench (spec/graphical-languages.md §3).
# It is run through Node, bundled at `wasmplc-toolchain/wasmplc-build/graphical/generate.mjs`:
# there is still exactly one implementation of the generator, so a diagram
# cannot compile one way in the browser and another way in a test (see
# spec/graphical-languages.md §12 for the alternatives rejected).

GENERATOR = TOOLCHAIN_DIR / "graphical" / "generate.mjs"

#: The exit code the generator uses for "your diagram is invalid" as
#: opposed to "your command line is wrong" - kept in sync with
#: headless-cli.ts.
GENERATOR_EXIT_DOCUMENT = 2

GRAPHICAL_SUFFIXES = {".sfc", ".fbd", ".ld", ".lblk"}


class GeneratorError(Exception):
    """The generator could not run, or the document is invalid."""


def node_executable() -> str | None:
    import shutil

    return os.environ.get("WASMPLC_NODE") or shutil.which("node")


def generator_available() -> tuple[bool, str]:
    """(usable, reason). A test that needs a diagram built can skip on
    this rather than fail where Node is not installed - Node is not
    vendored, as matiec is not."""
    if node_executable() is None:
        return False, "node not found on PATH (set $WASMPLC_NODE to override)"
    if not GENERATOR.exists():
        return False, f"{GENERATOR} is missing - run `pnpm run build:generator` in workbench/"
    return True, ""


def generate_project(project_dir: str | Path) -> list[tuple[str, str]]:
    """Runs the project's documents through the generator and returns the
    build payload as [(name, content)] - graphical documents replaced by
    their generated ST, wasmplc.json re-serialized from the task model,
    everything else passed through untouched."""
    ok, reason = generator_available()
    node = node_executable()
    if not ok or node is None:
        raise GeneratorError(
            f"cannot generate ST from graphical documents: {reason}. "
            "Build the project in the Workbench and use its .wasm instead, "
            "or install Node (see spec/graphical-languages.md §12)."
        )
    project_dir = Path(project_dir)
    if not project_dir.is_dir():
        raise GeneratorError(f"{project_dir} is not a directory")

    done = subprocess.run(
        [node, str(GENERATOR), str(project_dir)],
        capture_output=True, text=True,
    )
    if done.returncode == GENERATOR_EXIT_DOCUMENT:
        # The diagram is wrong - surface the generator's own message, which
        # is the same text the Workbench shows as a build error.
        raise GeneratorError(done.stderr.strip())
    if done.returncode != 0:
        raise GeneratorError(f"generator failed ({done.returncode}): {done.stderr.strip()}")
    payload = json.loads(done.stdout)
    return [(f["name"], f["content"]) for f in payload["files"]]


def is_graphical(path: str | Path) -> bool:
    return Path(path).suffix.lower() in GRAPHICAL_SUFFIXES


def build_binary() -> str:
    """The `wasmplc-build` a build runs: `$WASMPLC_BUILD_BIN`, else the
    checkout's `target/release/wasmplc-build`, else `wasmplc-build` on PATH.
    None of them is a configuration error that says how to get one."""
    import shutil

    named = os.environ.get("WASMPLC_BUILD_BIN")
    if named:
        return named
    if CHECKOUT_BUILD_BIN.is_file():
        return str(CHECKOUT_BUILD_BIN)
    found = shutil.which("wasmplc-build")
    if found:
        return found
    raise PlcTestError(
        "wasmplc-build is not built - run `cargo build --release` in wasmplc-server, "
        "put wasmplc-build on PATH, or set $WASMPLC_BUILD_BIN"
    )


def matiec_env() -> tuple[str | None, str | None]:
    """The matiec paths from the environment, as the toolchain reads them:
    `WASMPLC_MATIEC_DIR` is the one-var form (the checkout root - `iec2c`
    sits at its top after `make`, `lib/` beside it); the explicit
    `WASMPLC_MATIEC_BIN` / `WASMPLC_MATIEC_LIB` pair still wins wherever it
    is set, for layouts that differ."""
    d = os.environ.get("WASMPLC_MATIEC_DIR")
    bin_path = os.environ.get("WASMPLC_MATIEC_BIN") or (str(Path(d) / "iec2c") if d else None)
    lib_path = os.environ.get("WASMPLC_MATIEC_LIB") or (str(Path(d) / "lib") if d else None)
    return bin_path, lib_path

#: scan_engine caps one `step` request (wasmplc-runtime-linux/spec/scan-engine-protocol.md §2);
#: longer runs are chunked here rather than rejected, so a test can
#: advance minutes of program time without knowing the limit exists.
MAX_STEP_CYCLES = 1000

_STRUCT_FMT = {
    "SINT": "<b", "USINT": "<B", "BYTE": "<B",
    "INT": "<h", "UINT": "<H", "WORD": "<H",
    "DINT": "<i", "UDINT": "<I", "DWORD": "<I",
    "LINT": "<q", "ULINT": "<Q", "LWORD": "<Q",
    "REAL": "<f", "LREAL": "<d",
}

#: A duration, a date or a time (wasmplc-core/spec/abi.md §6): IEC's signed 64-bit
#: nanoseconds. DATE and DT count from 1970, TOD from midnight.
_NANOSECONDS = struct.Struct("<q")
_TIME_TYPES = frozenset({"TIME", "DATE", "TOD", "DT"})
_EPOCH = datetime(1970, 1, 1)


def _compiler_flags(
    matiec_bin: str | None, matiec_lib: str | None, compiler: str | None = None
) -> list[str]:
    """What wasmplc-build is told of the IEC compiler: the one asked for,
    else the one WASMPLC_COMPILER names (wasmplc-core/spec/abi-revision.md §11),
    iecf unless said, as the build - and with matiec, its paths, which a build
    with it cannot do without. Another compiler is the build's to find, and to
    say is missing."""
    name = (compiler or os.environ.get("WASMPLC_COMPILER") or "iecf").strip().lower()
    if name != "matiec":
        return ["--compiler", name]
    env_bin, env_lib = matiec_env()
    matiec_bin = matiec_bin or env_bin
    matiec_lib = matiec_lib or env_lib
    if not matiec_bin or not matiec_lib:
        raise PlcTestError(
            "matiec is not configured - set WASMPLC_MATIEC_DIR to your matiec "
            "checkout (wasmplc-toolchain/wasmplc-build/README.md; matiec is separately licensed and "
            "not vendored), or pass an already-built .wasm to PlcProgram(...)"
        )
    return ["--compiler", "matiec", "--matiec-bin", matiec_bin, "--matiec-lib", matiec_lib]


#: Compiling with matiec costs seconds; a suite that builds the same
#: source in twenty tests should pay that once. Keyed by every input that
#: can change the artifact, including the source's mtime, so editing the
#: program mid-session cannot serve a stale build. This is the run's own
#: memory of what it built; the builds themselves are kept on disk
#: (build_cache_root), for the next run too.
_BUILD_CACHE: dict[tuple, Path] = {}

#: How long a kept build may go unused before the next new build removes it.
KEPT_UNUSED_FOR_S = 7 * 24 * 3600


def build_cache_root() -> Path:
    """Where built programs are kept between runs, as the Rust plctest keeps
    them: `$XDG_CACHE_HOME/wasmplc/plctest`, else `~/.cache/wasmplc/plctest`.
    One folder, reused: a temporary folder for each build, never removed,
    left a dozen folders in /tmp every run."""
    base = os.environ.get("XDG_CACHE_HOME")
    if not base or not Path(base).is_absolute():
        base = str(Path.home() / ".cache")
    return Path(base) / "wasmplc" / "plctest"


def _file_identity(text: str) -> str | None:
    """A file's size and mtime, when `text` names one."""
    path = Path(text)
    try:
        if path.is_file():
            stat = path.stat()
            return f"{stat.st_size}:{stat.st_mtime_ns}"
    except OSError:
        pass
    return None


def _kept_build(key: tuple, name: str, run_build) -> Path:
    """The module `run_build(work)` makes as `work/name`, kept under
    build_cache_root() in a folder of its own for `key`.

    KEPT BETWEEN RUNS, so what can change between them without a word on
    the command line is in the key too: each program named (wasmplc-build,
    a compiler's path in a flag or $WASMPLC_IECF_BIN) as it is on disk, and
    the toolchain's own files the build reads (the glue C beside this
    file). Each build works in a folder of its own and the module is then
    renamed into place, so two runs building one key at once never see half
    a module."""
    import hashlib

    named = [build_binary(), *map(str, key), os.environ.get("WASMPLC_IECF_BIN", "")]
    identities = [(text, identity) for text in named if (identity := _file_identity(text))]
    newest_toolchain_file = max(
        (p.stat().st_mtime_ns for p in TOOLCHAIN_DIR.iterdir() if p.is_file()), default=0
    )
    full_key = repr((key, os.environ.get("WASMPLC_IECF_BIN"), identities, newest_toolchain_file))
    entry = build_cache_root() / hashlib.sha256(full_key.encode()).hexdigest()[:32]
    kept = entry / name
    if kept.exists():
        os.utime(kept)  # used: not removed as unused
        return kept
    if not entry.exists():
        _remove_unused_builds(entry.parent)
    entry.mkdir(parents=True, exist_ok=True)
    work = Path(tempfile.mkdtemp(prefix="build-", dir=entry))
    run_build(work)
    os.replace(work / name, kept)
    return kept


def _remove_unused_builds(root: Path) -> None:
    """Removes every kept build not used for KEPT_UNUSED_FOR_S: each edit of
    a source is a key of its own, and a cache nobody empties only grows."""
    import shutil

    if not root.is_dir():
        return
    now = time.time()
    for entry in root.iterdir():
        if not entry.is_dir():
            continue
        # The folder's own time is when a build was last made in it; a
        # module's, when it was last used.
        times = [entry.stat().st_mtime, *(p.stat().st_mtime for p in entry.iterdir())]
        if now - max(times) > KEPT_UNUSED_FOR_S:
            shutil.rmtree(entry, ignore_errors=True)


class PlcTestError(Exception):
    """A problem with the program or the harness - never a failed
    assertion. Raised loudly rather than returning a wrong value, so a
    broken setup can't read as a passing test."""


class PlcFault(PlcTestError):
    """The program trapped. Carries the runtime's own trap text."""


def _decode(region: bytes, sym: dict) -> Any:
    """One symbol out of a region snapshot, by its declared IEC type -
    the Python twin of the browser simulator's decodeValue()."""
    off, kind = sym["offset"], sym["type"].upper()
    if kind == "BOOL":
        byte = region[off]
        return bool((byte >> sym["bit"]) & 1) if sym.get("bit") is not None else byte != 0
    if kind in _TIME_TYPES:
        (ns,) = _NANOSECONDS.unpack_from(region, off)
        # Toward zero, so the two parts have one sign.
        sec = abs(ns) // 1_000_000_000 * (1 if ns >= 0 else -1)
        return _decode_time(kind, sec, ns - sec * 1_000_000_000, sym["path"])
    if kind == "STRING":
        # STRING[n]: its characters, then a zero byte, in n + 1 bytes. It
        # is read to the first zero and never past its own bytes - a
        # corrupt one must not read the next variable. One byte is one
        # character code, read as Latin-1 (wasmplc-core/spec/abi.md §6): `'$E9'` is 'é'.
        raw = bytes(region[off : off + sym["size"] - 1])
        return raw.split(b"\0", 1)[0].decode("latin-1")
    fmt = _STRUCT_FMT.get(kind)
    if fmt is None:
        raise PlcTestError(
            f"{sym['path']} is a {sym['type']}, which this harness can't read yet "
            "- only the elementary types in wasmplc-core/spec/abi.md §6 are mapped"
        )
    return struct.unpack_from(fmt, region, off)[0]


def _decode_time(kind: str, sec: int, nsec: int, path: str) -> Any:
    """Seconds and nanoseconds as Python's own types: TIME a timedelta,
    DATE a date, TOD a time, DT a naive datetime (there is no time
    zone). Python resolves microseconds, so the nanoseconds below one
    are dropped - the program clock moves in whole microseconds anyway
    (matiec_glue.c, __CURRENT_TIME)."""
    span = timedelta(seconds=sec, microseconds=nsec // 1000)
    try:
        if kind == "TIME":
            return span
        if kind == "DATE":
            return (_EPOCH + span).date()
        if kind == "TOD":
            return (datetime.combine(date.min, datetime.min.time()) + span).time()
        return _EPOCH + span
    except OverflowError as exc:
        raise PlcTestError(
            f"{path}: the {kind} holds {sec} s + {nsec} ns, which Python's {kind} type "
            "cannot represent"
        ) from exc


def _encode(sym: dict, value: Any) -> bytes:
    """The value's bytes, as the engineering server encodes a write
    (server/src/variables.rs `Symbol::bytes_of`): the scan engine copies bytes
    and never guesses a type from a number."""
    kind = sym["type"]
    if kind == "BOOL":
        return b"\x01" if value else b"\x00"
    fmt = _STRUCT_FMT.get(kind)
    if fmt is None:
        raise PlcTestError(
            f"{sym['path']}: writing a {kind} is not supported yet - only BOOL and numbers"
        )
    try:
        return struct.pack(fmt, value)
    except struct.error as exc:
        raise PlcTestError(f"{sym['path']}: {value!r} does not fit a {kind}") from exc


def _region_of(sym: dict) -> str:
    flags = sym.get("flags", [])
    if "retain" in flags:
        return "retain"
    if "aux" in flags:
        return "aux"
    return "pi"


class PlcProgram:
    """A loaded, activated program under test. Use it as a context
    manager; leaving the block stops the scan engine."""

    def __init__(self, wasm: str | Path, *, scan_engine: str | Path | None = None, dt_us: int = 1000):
        self._wasm = Path(wasm)
        self._binary = Path(scan_engine or os.environ.get("WASMPLC_SCAN_BIN") or DEFAULT_SCAN_ENGINE)
        self._proc = None
        self._client = None
        self._tmp = None
        if not self._wasm.exists():
            raise PlcTestError(f"{self._wasm} does not exist")
        if not self._binary.exists():
            raise PlcTestError(
                f"{self._binary} is not built - run wasmplc-runtime-linux/build.sh, "
                "or pass scan_engine=... / set $WASMPLC_SCAN_BIN"
            )
        self._dt_us = dt_us
        self._interval_cache: int | None = None
        self._activated = False
        self._start_host()
        self._load()
        self.reset()

    # -- lifecycle ---------------------------------------------------------

    def _start_host(self) -> None:
        self._tmp = tempfile.TemporaryDirectory(prefix="plctest-")
        sock = Path(self._tmp.name) / "scan.sock"
        self._proc = subprocess.Popen(
            [str(self._binary), "--socket", str(sock), "--dt-us", str(self._dt_us)],
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
        )
        deadline = time.time() + 5.0
        while not sock.exists():
            if self._proc.poll() is not None:
                out = self._proc.stdout.read() if self._proc.stdout else ""
                raise PlcTestError(f"scan_engine exited before it was ready:\n{out}")
            if time.time() > deadline:
                self.close()
                raise PlcTestError("scan_engine never created its control socket")
            time.sleep(0.005)
        self._client = Client(sock)

    def _load(self) -> None:
        r = self._call("load", slot="A", path=str(self._wasm.resolve()))
        self.identity = r.get("identity") or {}
        self._symbols: dict[str, dict] = {}
        self._paths: list[str] = []
        for sym in self._call("symbols", slot="A")["symbols"]:
            self._paths.append(sym["path"])
            self._symbols[sym["path"].upper()] = sym
            # Short name too, so a test says plc["start"] instead of
            # RES0.INSTANCE0.START. A short name shared by two
            # symbols is left ambiguous on purpose - see _symbol().
            short = sym["path"].rsplit(".", 1)[-1].upper()
            if short in self._symbols and self._symbols[short] is not sym:
                self._symbols[short] = {"__ambiguous__": short}
            else:
                self._symbols[short] = sym

    def reset(self) -> None:
        """Cold restart: re-initialize the program and clear retained
        values - what a power cycle does, and what each test wants at its
        start. Also clears a FAULT, so one trapping test doesn't poison
        the next."""
        self._call("stop")  # unconditional; cold activation requires STOP
        try:
            if self._activated:
                self._call("reset", mode="cold")
            else:
                self._call("activate", slot="A", mode="cold")
                self._activated = True
        except PlcTestError as exc:
            # A program whose init traps is REFUSED, not activated (a
            # Python module body that raised is the case that produces
            # one). The trap message alone says "unreachable"; the
            # traceback is in the log ring, and a test author reading a
            # failure deserves the file and line.
            raise PlcTestError(f"{exc}\n{self._python_fault()}") from None

    def close(self) -> None:
        if self._client is not None:
            try:
                self._client.close()
            except OSError:
                pass
            self._client = None
        if self._proc is not None:
            self._proc.terminate()
            try:
                self._proc.wait(timeout=2)
            except subprocess.TimeoutExpired:
                self._proc.kill()
                self._proc.wait()
            self._proc = None
        if self._tmp is not None:
            self._tmp.cleanup()
            self._tmp = None

    def __enter__(self) -> "PlcProgram":
        return self

    def __exit__(self, *exc) -> None:
        self.close()

    def _call(self, cmd: str, **params) -> dict:
        if self._client is None:
            raise PlcTestError(f"{cmd}: the program is closed")
        r = self._client.call(cmd, **params)
        if not r.get("ok"):
            err = r.get("error") or {}
            raise PlcTestError(f"{cmd}: {err.get('code', '?')} {err.get('message', r)}")
        return r

    # -- construction ------------------------------------------------------

    @classmethod
    def build(
        cls,
        source: str | Path,
        *,
        matiec_bin: str | None = None,
        matiec_lib: str | None = None,
        io_map: str | Path | None = None,
        config: str | Path | None = None,
        compiler: str | None = None,
        **kwargs,
    ) -> "PlcProgram":
        """Compile a source with the real toolchain, then load it. matiec
        paths default to $WASMPLC_MATIEC_DIR (or the explicit
        $WASMPLC_MATIEC_BIN / $WASMPLC_MATIEC_LIB pair). `compiler` names
        the IEC compiler for this one build, over $WASMPLC_COMPILER -
        wasmplc-compare builds one source with each.

        Takes an `.st`/`.il` file, a graphical document (`.sfc`/`.fbd`/
        `.ld`, or a `.lblk` block program - its containing directory is treated as the project, since
        a diagram needs the project's task model and sibling POUs), or a
        project directory outright.
        """
        source = Path(source)
        if source.is_dir():
            return cls.build_project(
                source, matiec_bin=matiec_bin, matiec_lib=matiec_lib, compiler=compiler, **kwargs
            )
        if not source.exists():
            raise PlcTestError(f"{source} does not exist")
        if is_graphical(source):
            # A diagram is not independently buildable: its CONFIGURATION
            # comes from the project's wasmplc.json and its block catalog
            # from sibling POUs. Building the containing project is the
            # only thing that can be meant.
            return cls.build_project(
                source.parent, matiec_bin=matiec_bin, matiec_lib=matiec_lib, compiler=compiler,
                **kwargs
            )
        flags = _compiler_flags(matiec_bin, matiec_lib, compiler)
        key = (
            str(source.resolve()), source.stat().st_mtime_ns,
            str(io_map or ""), str(config or ""), *flags,
        )
        out = _BUILD_CACHE.get(key)
        if out is None or not out.exists():
            name = source.stem + ".wasm"

            def run_build(work: Path) -> None:
                cmd = [
                    build_binary(), "st", str(source),
                    "-o", str(work / name),
                    *flags,
                    "--name", source.stem,
                ]
                if io_map:
                    cmd += ["--io-map", str(io_map)]
                if config:
                    cmd += ["--config", str(config)]
                done = subprocess.run(cmd, capture_output=True, text=True)
                if done.returncode != 0:
                    raise PlcTestError(
                        f"building {source.name} failed:\n{done.stdout}{done.stderr}"
                    )

            out = _kept_build(key, name, run_build)
            _BUILD_CACHE[key] = out
        return cls(out, **kwargs)

    @classmethod
    def build_project(
        cls,
        project_dir: str | Path,
        *,
        matiec_bin: str | None = None,
        matiec_lib: str | None = None,
        py_debug: bool = False,
        compiler: str | None = None,
        **kwargs,
    ) -> "PlcProgram":
        """Build a whole project directory - a project as plain files on
        disk: ST/IL sources, graphical documents, `io_map.json`,
        `wasmplc.json`. That is the layout an archive carries (POST /projects/import
        reads one); the engineering server
        itself keeps projects as rows since spec/projects.md §5, and this
        never went through it anyway.

        Graphical documents are generated to ST first, by running the
        Workbench's OWN generator under Node (generate_project above) -
        one implementation, so a diagram cannot compile differently here
        than on screen. Requires Node; without it this raises and says so,
        rather than silently skipping the diagram.

        The ST files are then concatenated exactly as the build service
        does (server/src/builds.rs: matiec's iec2c takes one input file,
        while a project's POUs may legally span several), so what gets
        compiled is what a real build would compile.
        """
        project_dir = Path(project_dir)
        if not project_dir.is_dir():
            raise PlcTestError(f"{project_dir} is not a directory")
        flags = _compiler_flags(matiec_bin, matiec_lib, compiler)

        # Cache on the whole directory's content, not one file's mtime:
        # any file in it can change what gets built.
        stamp = tuple(sorted(
            (p.name, p.stat().st_mtime_ns) for p in project_dir.iterdir() if p.is_file()
        ))
        key = (str(project_dir.resolve()), stamp, *flags, py_debug)
        out = _BUILD_CACHE.get(key)
        if out is None or not out.exists():
            wasm_name = project_dir.name + ".wasm"

            def run_build(work: Path) -> None:
                try:
                    payload = generate_project(project_dir)
                except GeneratorError as e:
                    raise PlcTestError(str(e)) from None

                reserved = {"io_map.json", "wasmplc.json"}
                st_sources = [
                    c for name, c in payload
                    if name not in reserved and not name.endswith(".py")
                ]
                py_names = [name for name, _ in payload if name.endswith(".py")]
                # Python-only projects are legal: the build generates the
                # reserved idle PROGRAM matiec's grammar requires.
                if not st_sources and not py_names:
                    raise PlcTestError(f"{project_dir} has no source files to build")
                source_path = work / "project.st"
                source_path.write_text("\n\n".join(st_sources))

                cmd = [
                    build_binary(), "st", str(source_path),
                    "-o", str(work / wasm_name),
                    *flags,
                    "--name", project_dir.name,
                ]
                for name, content in payload:
                    if name in reserved or name.endswith(".py"):
                        # Python task files ride as --py (frozen to bytecode,
                        # never concatenated as ST) - same partition the build
                        # service applies (spec/languages.md §4).
                        path = work / name
                        path.write_text(content)
                        if name == "io_map.json":
                            cmd += ["--io-map", str(path)]
                        elif name == "wasmplc.json":
                            cmd += ["--config", str(path)]
                        else:
                            cmd += ["--py", str(path)]
                if py_debug:
                    # The statement-stepping debug artifact (spec/debugging.md
                    # 2b) - NOTE: scan engine refuses to load it, so a debug
                    # build is only useful to tests that drive the module some
                    # other way (Node, like wasmplc-toolchain/wasmplc-build/tests/py_debug_drive.js).
                    cmd += ["--py-debug"]
                done = subprocess.run(cmd, capture_output=True, text=True)
                if done.returncode != 0:
                    raise PlcTestError(f"building {project_dir.name} failed:\n{done.stdout}{done.stderr}")

            out = _kept_build(key, wasm_name, run_build)
            _BUILD_CACHE[key] = out
        return cls(out, **kwargs)

    # -- symbols -----------------------------------------------------------

    @property
    def symbols(self) -> list[str]:
        """Every symbol's full path - for discovery from a REPL or a
        failing test."""
        return sorted(self._paths)

    def _symbol(self, name: str) -> dict:
        sym = self._symbols.get(name.upper())
        if sym is None and "." in name:
            # A full path written before wasmplc-2 began with the
            # configuration's name (wasmplc-core/spec/abi.md §4): read without it.
            sym = self._symbols.get(name.upper().split(".", 1)[1])
        if sym is None:
            near = [p for p in sorted(self._paths) if name.upper() in p.upper()]
            hint = near or sorted(self._paths)[:8]
            raise PlcTestError(f'no symbol "{name}" in this program - did you mean: {", ".join(hint)}')
        if "__ambiguous__" in sym:
            matches = [p for p in sorted(self._paths) if p.upper().rsplit(".", 1)[-1] == name.upper()]
            raise PlcTestError(
                f'"{name}" is ambiguous - {" and ".join(matches)} both end in it; '
                "use the full path"
            )
        return sym

    def __contains__(self, name: str) -> bool:
        key = name.upper()
        return key in self._symbols or ("." in key and key.split(".", 1)[1] in self._symbols)

    def __getitem__(self, name: str) -> Any:
        sym = self._symbol(name)
        return _decode(self._snapshot()[_region_of(sym)], sym)

    def __setitem__(self, name: str, value: Any) -> None:
        sym = self._symbol(name)
        # EVERY VARIABLE TAKES A WRITE, the way an operator's setpoint does
        # on any PLC (wasmplc-core/spec/abi.md §5c): one with no address through the
        # program itself, so the next scan uses it instead of publishing
        # the old value over it. What a function block then does with a
        # written pin is the block's own logic, as on any PLC.
        data = _encode(sym, value)
        write = {"region": _region_of(sym), "offset": sym["offset"], "size": len(data),
                 "bytes": data.hex()}
        if sym.get("bit") is not None:
            write["bit"] = sym["bit"]  # a byte-wide write would clobber 7 siblings
        self._call("write", writes=[write])

    # -- timing ------------------------------------------------------------
    #
    # Read the module docstring before using these: measurements taken
    # under `step` are optimistic, so a failure is conclusive and a pass
    # is not proof the program fits on a device.

    def timing(self, *, reset: bool = False) -> dict[str, Any]:
        """The runtime's scan-time window: `execution` (min/max/mean and
        p50/p99/p99.9, all in microseconds), `scans`, `interval_us`.

        `reset=True` starts a fresh window first, which is how a test
        measures one phase of a program rather than everything since it
        was activated.
        """
        w = self._call("perf", reset=True) if reset else self._call("perf")
        w.pop("jitter", None)  # undefined under `step` - see the docstring
        return w

    def measure(self, ticks: int, *, warmup: int = 20) -> dict[str, Any]:
        """Run `ticks` executions and return the window for exactly those.

        `warmup` ticks run first and are thrown away with the window: the
        first executions of a program pay for cold caches and lazily
        touched pages, and charging them to a steady-state measurement is
        how a threshold ends up tuned to the wrong thing.
        """
        if warmup:
            self.tick(warmup)
        self._call("perf", reset=True)
        self.tick(ticks)
        return self.timing()

    def assert_fits(self, margin: float = 0.5, *, ticks: int = 200) -> dict[str, Any]:
        """Assert every scan fits `margin` x the task period.

        The one-way bound: under `step` the program runs in easier
        conditions than a device gives it, so failing here means it cannot
        fit at all. Returns the window, so a test can log it.
        """
        if not 0 < margin <= 1:
            raise PlcTestError(f"margin must be in (0, 1], got {margin}")
        w = self.measure(ticks)
        budget_us = w["interval_us"] * margin
        worst = w["execution"]["max_us"]
        if worst > budget_us:
            raise AssertionError(
                f"worst scan {worst} us exceeds {margin:.0%} of the "
                f"{w['interval_us']} us period ({budget_us:.0f} us) over {w['scans']} scans - "
                "and this ran under `step`, which is kinder than a device"
            )
        return w

    def assert_no_slower_than(
        self,
        baseline: str | Path,
        *,
        tolerance: float = 0.25,
        ticks: int = 200,
        update: bool | None = None,
    ) -> dict[str, Any]:
        """Assert the program is no more than `tolerance` slower than a
        recorded baseline - the durable form, because it compares this
        device with itself.

        Comparison is on the MEAN, which is not the obvious choice and is
        forced by resolution: the runtime reports scan durations in whole
        microseconds, so a ladder scan that really costs 0.4 us reports 0
        or 1 and a minimum-based comparison is quantization noise with a
        ratio taken of it. The mean is a sum over hundreds of scans, so it
        has sub-microsecond resolution by construction. The warm-up
        discard in measure() is what keeps a cold cache out of it, since
        the mean cannot shrug off outliers the way a minimum does.

        `tolerance` defaults to 25%: the runtime's histogram is exact to
        ~12%, and a bound tighter than the instrument fails on itself.

        Missing baseline: written, and the test passes with a message -
        the first run records rather than fails. Refresh a stale one
        deliberately with `update=True` or PLCTEST_UPDATE_BASELINE=1;
        never let a slow change quietly rewrite its own bar.
        """
        path = Path(baseline)
        if update is None:
            update = os.environ.get("PLCTEST_UPDATE_BASELINE") == "1"
        w = self.measure(ticks)
        now = w["execution"]["mean_us"]

        if update or not path.exists():
            existed = path.exists()
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(
                json.dumps({"mean_us": now, "ticks": ticks, "scans": w["scans"]}, indent=2) + "\n"
            )
            print(f"plctest: {'updated' if existed else 'recorded'} baseline {path} at {now:.3f} us")
            return w

        recorded = json.loads(path.read_text())
        was = recorded.get("mean_us", recorded.get("min_us", 0))
        if was <= 0:
            return w
        change = (now - was) / was
        if change > tolerance:
            raise AssertionError(
                f"mean scan {now:.3f} us against a {was:.3f} us baseline - {change:.0%} slower, "
                f"over the {tolerance:.0%} tolerance ({path}). Re-record with "
                "PLCTEST_UPDATE_BASELINE=1 if the change is intended"
            )
        return w

    def snapshot(self) -> dict[str, Any]:
        """Every symbol's current value at ONE instant, by full path. A
        test asserting on several variables at once wants them from the
        same scan, which repeated `plc[...]` reads cannot promise."""
        regions = self._snapshot()
        out = {}
        for path in self._paths:
            sym = self._symbols[path.upper()]
            out[path] = _decode(regions[_region_of(sym)], sym)
        return out

    def _snapshot(self) -> dict:
        return read_shm_consistent(self._call("status")["shm"])

    # -- time --------------------------------------------------------------

    @property
    def interval_us(self) -> int:
        """The program's tick period: its fastest task's interval, which
        every other task's is a multiple of. Falls back to the scan
        period for modules that carry no task metadata."""
        if self._interval_cache is None:
            tasks = self._call("status").get("tasks") or []
            intervals = [t["interval_us"] for t in tasks if t.get("interval_us")]
            self._interval_cache = min(intervals) if intervals else self._dt_us
        return self._interval_cache

    def _step(self, cycles: int) -> None:
        while cycles > 0:
            chunk = min(cycles, MAX_STEP_CYCLES)
            self._call("step", cycles=chunk)
            cycles -= chunk
            if self.state == "FAULT":
                raise PlcFault(f"the program trapped and is in FAULT: {self._last_trap()}")

    def tick(self, n: int = 1) -> None:
        """Run the program `n` times. This is the unit a PLC test thinks
        in: one tick is one execution of the task, whatever cycle period
        the scan engine underneath happens to use."""
        if n < 1:
            raise PlcTestError(f"tick(n) needs n >= 1, got {n}")
        per_tick = max(1, round(self.interval_us / self._dt_us))
        self._step(per_tick * n)

    def advance(self, seconds: float) -> None:
        """Advance `seconds` of program time - what a TON test needs.
        Rounded UP to a whole tick, since a fraction of a tick is not
        something the program can observe."""
        interval_s = self.interval_us / 1_000_000
        self.tick(max(1, int(-(-seconds // interval_s))))

    # -- introspection -----------------------------------------------------

    @property
    def state(self) -> str:
        """STOP, RUN or FAULT, as the runtime itself reports it."""
        return self._call("status").get("state", "?")

    @property
    def scan_count(self) -> int:
        return self._snapshot()["scan_count"]

    def log(self, since: int = 0) -> list[dict]:
        """The device log (wasmplc-runtime-linux/spec/scan-engine-protocol.md) - where the trap
        text of a FAULT and any driver complaints land."""
        return self._call("log", since=since)["entries"]

    def _python_fault(self) -> str:
        """What the module wrote into its log ring about this failure - a
        Python traceback, say. The module clears the ring first (wasmplc-core/spec/abi.md
        §2), so what is there is exactly this fault's report."""
        lines = [e["text"] for e in self.log() if e.get("source") == "program"]
        return "\n".join(lines) if lines else "(the program wrote nothing into the device log)"

    def _last_trap(self) -> str:
        trap = "no trap message in the device log"
        for entry in reversed(self.log()):
            if entry["severity"] == "E" and entry["source"] == "runtime":
                trap = entry["text"]
                break
        # A module that says why it stopped (its log ring, wasmplc-core/spec/abi.md §2
        # - "division by zero in MAIN, line 7") says more than the trap.
        reason = self._call("status").get("fault_reason")
        return f"{reason} ({trap})" if reason and reason not in trap else trap
