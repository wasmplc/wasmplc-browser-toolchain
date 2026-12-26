"""conftest.py - fixtures for test_plctest.py, the tests of plctest.py.

plctest.py is the shipped Python PLC test harness (spec/languages.md §8.1);
the toolchain itself is Rust and is tested by tests/*.rs. These fixtures
are the few test_plctest.py takes: the scan engine it runs on, and the IEC
compiler a test builds with, once per compiler installed.
"""
import os
import sys
from pathlib import Path

import pytest

TOOLCHAIN_DIR = Path(__file__).resolve().parent.parent
REPO_ROOT = TOOLCHAIN_DIR.parent.parent   # the checkout: the toolchain is in wasmplc-server/
SCAN_BINARY = REPO_ROOT / "wasmplc-runtime-linux" / "scan_engine"

sys.path.insert(0, str(TOOLCHAIN_DIR))

from plctest import matiec_env  # noqa: E402 - found through the path above

#: Every compiler the toolchain has, in the order a test runs on them.
COMPILERS = ("iecf", "matiec")


@pytest.fixture(scope="session", autouse=True)
def _isolated_build_cache(tmp_path_factory):
    """What plctest keeps between runs ($XDG_CACHE_HOME/wasmplc/plctest), and
    what a build keeps for the next, go to the run's own cache, never the
    developer's real ~/.cache. One for the whole run: what is kept is keyed
    by what was built, not by which test asked."""
    before = os.environ.get("XDG_CACHE_HOME")
    os.environ["XDG_CACHE_HOME"] = str(tmp_path_factory.mktemp("xdg-cache"))
    yield
    if before is None:
        os.environ.pop("XDG_CACHE_HOME", None)
    else:
        os.environ["XDG_CACHE_HOME"] = before


@pytest.fixture(scope="session")
def scan_engine_binary():
    if not SCAN_BINARY.exists():
        pytest.skip(f"{SCAN_BINARY} not built - run wasmplc-runtime-linux/build.sh first")
    return SCAN_BINARY


def installed_compiler(name: str) -> str:
    """`name`, when this machine has it - or the test skips, saying what is
    missing (wasmplc-toolchain/wasmplc-build/IECF.md, wasmplc-toolchain/wasmplc-build/MATIEC.md)."""
    import shutil

    if name == "iecf":
        path = os.environ.get("WASMPLC_IECF_BIN") or shutil.which("iecf")
        if not path or not Path(path).exists():
            pytest.skip("iecf not configured (WASMPLC_IECF_BIN / PATH) - see wasmplc-toolchain/wasmplc-build/IECF.md")
        return name
    bin_path, lib_path = matiec_env()
    if not bin_path or not Path(bin_path).exists():
        pytest.skip("matiec not configured (WASMPLC_MATIEC_DIR) - see wasmplc-toolchain/wasmplc-build/MATIEC.md")
    if not lib_path or not Path(lib_path).is_dir():
        pytest.skip("matiec lib/ not found (WASMPLC_MATIEC_DIR/_LIB)")
    return name


@pytest.fixture(scope="session", params=COMPILERS)
def compiler(request):
    """THE COMPILER A TEST BUILDS WITH, ONE RUN PER COMPILER INSTALLED: a
    test of what a program does holds for every compiler. plctest's builds
    read WASMPLC_COMPILER, so it is set for the run."""
    chosen = installed_compiler(request.param)
    before = os.environ.get("WASMPLC_COMPILER")
    os.environ["WASMPLC_COMPILER"] = chosen
    yield chosen
    if before is None:
        os.environ.pop("WASMPLC_COMPILER", None)
    else:
        os.environ["WASMPLC_COMPILER"] = before
