"""test_plctest.py - the headless PLC test harness (spec/languages.md §8.1),
exercised the way a user would use it.

These tests are also the harness's worked example: `demo_ld.st` and
`demo_fbd.st` are the ladder and the function block diagram the graphical
pipeline produces, and everything below is what testing a diagram looks
like once it has been built. If you are here to learn the API, read
test_ladder_seal_in and test_fbd_warmup_timer and stop.

Everything runs against a real scan_engine and a real matiec, per
CLAUDE.md's verification bar - a harness whose own tests mocked the
runtime would be proving nothing about the runtime it exists to drive.
"""
import json

import pytest

from plctest import PlcFault, PlcProgram, PlcTestError, generator_available

pytestmark = pytest.mark.usefixtures("scan_engine_binary")

LD = "demo_ld.st"
FBD = "demo_fbd.st"


@pytest.fixture
def example(request, compiler):
    """Builds an examples/ program and yields it, closed on exit. The
    build is cached across tests by plctest itself; the scan engine is not
    (one program per test, so no test can see another's state)."""
    from plctest import TOOLCHAIN_DIR

    with PlcProgram.build(TOOLCHAIN_DIR / "examples" / request.param) as plc:
        yield plc


# -- the worked examples ---------------------------------------------------


@pytest.mark.parametrize("example", [LD], indirect=True)
def test_ladder_seal_in(example):
    """The seal-in latch from demo_ld.st, as a test of the RUNG:
    |--| start |--+--|/ halt |--( motor ), sealed by a motor contact."""
    plc = example
    assert plc["motor"] is False, "a cold-started latch must be open"

    plc["start"] = True
    plc.tick()
    assert plc["motor"] is True

    plc["start"] = False  # a momentary pushbutton, released
    plc.tick()
    assert plc["motor"] is True, "the seal-in contact should hold the rung"

    plc["halt"] = True
    plc.tick()
    assert plc["motor"] is False, "the NC halt contact should break the rung"

    plc["halt"] = False
    plc.tick()
    assert plc["motor"] is False, "and it must not re-latch on its own"


@pytest.mark.parametrize("example", [LD], indirect=True)
def test_ladder_edge_contact_fires_for_exactly_one_tick(example):
    """|P| is one execution wide. This is the assertion that is painful
    to make by hand on real hardware and trivial here."""
    plc = example
    plc["jog"] = True
    plc.tick()
    assert plc["pulsed"] is True

    plc.tick()
    assert plc["pulsed"] is False, "a rising-edge contact must not stay closed"

    plc["jog"] = False
    plc.tick()
    plc["jog"] = True
    plc.tick()
    assert plc["pulsed"] is True, "and it must fire again on the next rising edge"


@pytest.mark.parametrize("example", [FBD], indirect=True)
def test_fbd_warmup_timer(example):
    """demo_fbd.st: a latch feeding TON(PT := T#2s). Program time is
    driven by advance(), so a two-second timer takes no wall-clock
    seconds to test."""
    plc = example
    plc["start"] = True
    plc.tick()
    assert plc["run"] is True
    assert plc["warm"] is False, "the timer has not elapsed yet"

    plc.advance(1.0)
    assert plc["warm"] is False, "TON must not fire early"

    plc.advance(1.1)
    assert plc["warm"] is True, "TON should have elapsed by 2.1s"

    plc["halt"] = True
    plc.tick()
    assert plc["run"] is False
    assert plc["warm"] is False, "dropping IN must reset the timer"


# -- the harness's own contracts -------------------------------------------


@pytest.mark.parametrize("example", [LD], indirect=True)
def test_tick_is_a_task_execution_not_a_scan_cycle(example):
    """The whole reason tick() exists. demo_ld.st's task runs at T#10ms
    while the scan engine cycles at 1ms, so one tick is ten cycles - a test
    that stepped raw cycles would execute the program zero times and read
    a stale value that looks exactly like a real one."""
    plc = example
    assert plc.interval_us == 10_000

    before = plc.scan_count
    plc.tick()
    assert plc.scan_count - before == 10

    before = plc.scan_count
    plc.tick(3)
    assert plc.scan_count - before == 30


@pytest.mark.parametrize("example", [LD], indirect=True)
def test_advance_rounds_up_to_a_whole_tick(example):
    """A fraction of a tick is not observable, so asking for one must not
    quietly advance nothing."""
    plc = example
    before = plc.scan_count
    plc.advance(0.001)  # a tenth of one 10ms tick
    assert plc.scan_count - before == 10

    before = plc.scan_count
    plc.advance(0.25)  # 25 ticks
    assert plc.scan_count - before == 250


@pytest.mark.parametrize("example", [LD], indirect=True)
def test_long_runs_are_chunked_past_the_step_limit(example):
    """scan_engine rejects a step of more than 1000 cycles; advancing
    minutes of program time must still just work."""
    plc = example
    before = plc.scan_count
    plc.advance(30.0)  # 30_000 cycles = 30 step requests
    assert plc.scan_count - before == 30_000


@pytest.mark.parametrize("example", [LD], indirect=True)
def test_symbols_by_short_name_and_by_full_path(example):
    plc = example
    assert "RES0.INSTANCE0.MOTOR" in plc.symbols
    plc["RES0.INSTANCE0.START"] = True
    plc.tick()
    assert plc["motor"] is plc["RES0.INSTANCE0.MOTOR"] is True
    assert plc["Motor"] is True, "names are matched case-insensitively, like IEC itself"
    # A full path written before wasmplc-2, the configuration first, is the
    # same variable (wasmplc-core/spec/abi.md §4).
    assert "CONFIG0.RES0.INSTANCE0.MOTOR" in plc
    assert plc["CONFIG0.RES0.INSTANCE0.MOTOR"] is True


@pytest.mark.parametrize("example", [LD], indirect=True)
def test_an_unknown_name_names_the_alternatives(example):
    """A typo'd variable must fail loudly - silently reading FALSE would
    make a broken test pass."""
    plc = example
    with pytest.raises(PlcTestError) as e:
        plc["motr"]
    assert "motr" in str(e.value)
    with pytest.raises(PlcTestError) as e:
        plc["mot"] = True
    assert "MOTOR" in str(e.value).upper(), "the near-miss should be suggested"


@pytest.mark.parametrize("example", [FBD], indirect=True)
def test_function_block_pins_are_readable_and_writable(example):
    """A TON's own pins live in the aux region: readable (that is what
    makes a block's insides testable) and writable like any variable
    (wasmplc-core/spec/abi.md §5c). What the block then does with it is its own logic:
    matiec's TON leaves Q alone while timing, and clears it when IN drops."""
    plc = example
    plc["start"] = True
    plc.tick()
    assert plc["RES0.INSTANCE0.WARMUP.IN"] is True

    plc["RES0.INSTANCE0.WARMUP.Q"] = True
    plc.tick()
    assert plc["RES0.INSTANCE0.WARMUP.Q"] is True  # PT is 2 s: not the timer's doing
    plc["halt"] = True
    plc.tick()
    assert plc["RES0.INSTANCE0.WARMUP.Q"] is False


@pytest.mark.parametrize("example", ["demo_setpoint.st"], indirect=True)
def test_a_plain_variable_is_a_setpoint(example):
    """A plain VAR with no address - an operator's setpoint - written,
    and the program acts on it; a REAL written as a whole number is still
    a REAL (it went in as integer bytes once)."""
    plc = example
    plc.tick()
    assert plc["setpoint"] == 20.0 and plc["hot"] is False
    plc["setpoint"] = 60
    plc.tick()
    assert plc["setpoint"] == 60.0 and plc["hot"] is True
    plc["batches"] = 99  # VAR RETAIN
    plc.tick()
    assert plc["batches"] == 99


@pytest.mark.parametrize("example", [LD], indirect=True)
def test_snapshot_reads_every_variable_at_one_instant(example):
    plc = example
    plc["start"] = True
    plc.tick()
    snap = plc.snapshot()
    assert snap["RES0.INSTANCE0.MOTOR"] is True
    assert snap["RES0.INSTANCE0.START"] is True
    assert snap["RES0.INSTANCE0.HALT"] is False


@pytest.mark.parametrize("example", [LD], indirect=True)
def test_reset_cold_starts_the_program(example):
    """Each test wants a power-cycled PLC, not whatever the last one left
    behind."""
    plc = example
    plc["start"] = True
    plc.tick()
    assert plc["motor"] is True

    plc.reset()
    plc["start"] = False
    plc.tick()
    assert plc["motor"] is False, "a cold start must not leave the latch sealed"
    assert plc.state == "STOP"


# -- the diagram path (spec/graphical-languages.md §12) --------------------


@pytest.fixture
def ladder_project(compiler):
    """The demo ladder as a DIAGRAM - `latch.ld` plus the project's
    wasmplc.json - built headlessly through the Workbench's own generator.
    No browser anywhere in this fixture."""
    from plctest import TOOLCHAIN_DIR

    if not generator_available()[0]:
        pytest.skip(generator_available()[1])
    with PlcProgram.build(TOOLCHAIN_DIR / "examples" / "demo_ld_project" / "latch.ld") as plc:
        yield plc


def test_a_ladder_diagram_gets_a_regression_suite(ladder_project):
    """The whole point of §10: this is the same seal-in latch as
    test_ladder_seal_in, but the source under test is the drawing rather
    than hand-written ST. Before this, a diagram could only be tested by
    clicking it."""
    plc = ladder_project
    assert plc["motor"] is False

    plc["start"] = True
    plc.tick()
    assert plc["motor"] is True

    plc["start"] = False
    plc.tick()
    assert plc["motor"] is True, "the seal-in contact should hold the rung"

    plc["halt"] = True
    plc.tick()
    assert plc["motor"] is False


def test_the_diagrams_edge_contact_is_one_tick_wide(ladder_project):
    plc = ladder_project
    plc["jog"] = True
    plc.tick()
    assert plc["pulsed"] is True
    plc.tick()
    assert plc["pulsed"] is False


def test_the_diagram_and_the_hand_written_example_behave_identically(ladder_project, compiler):
    """demo_ld.st and demo_ld_project/latch.ld are the same ladder by two
    routes. test_headless_generate proves the TEXT matches; this proves
    the RUNNING PROGRAMS do - which is the claim that actually matters."""
    from plctest import TOOLCHAIN_DIR

    with PlcProgram.build(TOOLCHAIN_DIR / "examples" / LD) as hand_written:
        assert len(ladder_project.snapshot()) == 7, "an empty snapshot would compare equal to anything"
        for start, halt, jog in [(1, 0, 0), (0, 0, 0), (0, 1, 0), (0, 0, 1), (0, 0, 1)]:
            for plc in (ladder_project, hand_written):
                plc["start"], plc["halt"], plc["jog"] = bool(start), bool(halt), bool(jog)
                plc.tick()
            assert ladder_project.snapshot() == hand_written.snapshot()


TRAP = """PROGRAM Boom
VAR
    divisor AT %IW0 : INT;
    result AT %QW0 : INT;
END_VAR

result := 100 / divisor;

END_PROGRAM

CONFIGURATION Config0
    RESOURCE Res0 ON PLC
        TASK task0(INTERVAL := T#10ms, PRIORITY := 0);
        PROGRAM instance0 WITH task0 : Boom;
    END_RESOURCE
END_CONFIGURATION
"""


def test_a_trapping_program_raises_instead_of_reading_stale_values(compiler, tmp_path):
    """The single most important thing this harness must not do: let a
    crashed program look like a passing test. After a trap the process
    image simply stops changing, so silence would read as a stable
    correct value."""
    source = tmp_path / "boom.st"
    source.write_text(TRAP)
    with PlcProgram.build(source) as plc:
        plc["divisor"] = 0
        with pytest.raises(PlcFault) as e:
            plc.tick()
        assert "by zero" in str(e.value), "the trap text should reach the test"
        assert plc.state == "FAULT"

        # And a fault must not poison the rest of the suite.
        plc.reset()
        plc["divisor"] = 5
        plc.tick()
        assert plc["result"] == 20
        assert plc.state == "STOP"


def test_a_broken_diagram_reports_the_document_error(compiler, tmp_path):
    """A diagram IS buildable here now (spec/graphical-languages.md §12),
    so the interesting case is a bad one: the generator's own message has
    to reach the test, not a generic build failure."""
    if not generator_available()[0]:
        pytest.skip(generator_available()[1])
    (tmp_path / "rungs.ld").write_text('{"kind": "ld", "version": 0, "pou": "X", "nodes": [')
    with pytest.raises(PlcTestError) as e:
        PlcProgram.build(tmp_path / "rungs.ld")
    assert "json" in str(e.value).lower()


def test_a_missing_matiec_is_reported_as_configuration(tmp_path, monkeypatch):
    monkeypatch.delenv("WASMPLC_MATIEC_BIN", raising=False)
    monkeypatch.delenv("WASMPLC_MATIEC_LIB", raising=False)
    monkeypatch.delenv("WASMPLC_MATIEC_DIR", raising=False)
    source = tmp_path / "p.st"
    source.write_text("PROGRAM P VAR END_VAR END_PROGRAM")
    with pytest.raises(PlcTestError) as e:
        PlcProgram.build(source)
    assert "WASMPLC_MATIEC_DIR" in str(e.value)


def test_the_same_source_is_compiled_once(compiler):
    """matiec costs seconds; a suite that rebuilt per test would be too
    slow to run on every save, which is the only cadence that matters."""
    import plctest
    from plctest import TOOLCHAIN_DIR

    source = TOOLCHAIN_DIR / "examples" / LD
    plctest._BUILD_CACHE.clear()
    with PlcProgram.build(source) as first:
        artifact = first._wasm
    with PlcProgram.build(source) as second:
        assert second._wasm == artifact
    assert len(plctest._BUILD_CACHE) == 1


# -- timing (spec/languages.md §8.1) ---------------------------------------
#
# What these pin is the CONTRACT, not the speed: that a measurement covers
# exactly the ticks it was asked for, that the one-way bound fails on a
# program that cannot fit, and that a baseline is never silently rewritten.


@pytest.mark.parametrize("example", [LD], indirect=True)
def test_measure_covers_only_the_ticks_it_was_asked_for(example):
    example.tick(50)  # noise before the measurement
    w = example.measure(30, warmup=5)
    # The window counts SCANS while the API counts task TICKS, and this
    # program's task is slower than the scan period - so 30 ticks is 30 x
    # (task interval / scan period) scans, and neither the 50 earlier
    # ticks nor the 5 warm-up ones are in it.
    per_tick = round(example.interval_us / w["interval_us"])
    assert w["scans"] == 30 * per_tick


@pytest.mark.parametrize("example", [LD], indirect=True)
def test_timing_does_not_offer_jitter(example):
    """Nothing is tick-driven under `step`, so lateness there is undefined
    rather than merely unmeasured - offering the number would invite it to
    be believed."""
    example.tick(10)
    assert "jitter" not in example.timing()
    assert "execution" in example.timing()


@pytest.mark.parametrize("example", [LD], indirect=True)
def test_assert_fits_passes_a_program_that_fits(example):
    w = example.assert_fits(margin=0.5, ticks=50)
    assert w["execution"]["max_us"] <= w["interval_us"] * 0.5


@pytest.mark.parametrize("example", [LD], indirect=True)
def test_assert_fits_fails_and_says_it_ran_in_easier_conditions(example):
    with pytest.raises(AssertionError) as e:
        example.assert_fits(margin=0.000001, ticks=20)
    assert "kinder than a device" in str(e.value)


@pytest.mark.parametrize("example", [LD], indirect=True)
def test_a_missing_baseline_is_recorded_rather_than_failed(example, tmp_path):
    base = tmp_path / "baselines" / "motor.json"
    example.assert_no_slower_than(base, ticks=30)
    assert base.exists(), "the first run should record, not fail"
    assert json.loads(base.read_text())["mean_us"] >= 0


@pytest.mark.parametrize("example", [LD], indirect=True)
def test_a_slow_program_fails_against_its_baseline(example, tmp_path):
    base = tmp_path / "motor.json"
    # A baseline this program cannot possibly match: whole microseconds
    # would make a min-based comparison meaningless here (a fast ladder
    # scan reports 0), which is why the comparison is on the mean.
    base.write_text(json.dumps({"mean_us": 0.001, "ticks": 30}))
    with pytest.raises(AssertionError) as e:
        example.assert_no_slower_than(base, tolerance=0.25, ticks=30)
    assert "slower" in str(e.value)
    assert "PLCTEST_UPDATE_BASELINE=1" in str(e.value), (
        "the failure has to say how to re-record deliberately"
    )


@pytest.mark.parametrize("example", [LD], indirect=True)
def test_a_baseline_is_only_rewritten_when_asked(example, tmp_path):
    base = tmp_path / "motor.json"
    base.write_text(json.dumps({"mean_us": 0.001, "ticks": 30}))
    with pytest.raises(AssertionError):
        example.assert_no_slower_than(base, ticks=30)
    assert json.loads(base.read_text())["mean_us"] == 0.001, "a failing run rewrote its own bar"
    example.assert_no_slower_than(base, ticks=30, update=True)
    assert json.loads(base.read_text())["mean_us"] != 0.001


def test_time_date_and_string_read_as_pythons_own_types(compiler):
    """TIME/DATE/TOD/DT come out of matiec's seconds + nanoseconds as
    timedelta/date/time/datetime, a STRING as str (wasmplc-core/spec/abi.md §6)."""
    from datetime import date, datetime, time, timedelta

    from plctest import TOOLCHAIN_DIR

    with PlcProgram.build(TOOLCHAIN_DIR / "examples" / "demo_time_types.st") as plc:
        plc.tick(2)
        assert plc["ELAPSED"] == timedelta(milliseconds=1500 + 2 * 10)
        assert plc["HALF"] == timedelta(milliseconds=(1500 + 2 * 10) / 2)
        assert plc["SHIFT_START"] == time(14, 30, 17, 250000)
        assert plc["STAMP"] == datetime(2026, 10, 4, 14, 30, 17)
        assert plc["TODAY"] == date(2026, 10, 4)
        assert plc["HOLD"] == timedelta(seconds=5)
        assert plc["NOTE"] == "kept"
        assert plc["SINCE"] == date(2000, 1, 1)
