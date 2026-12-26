// py_debug_drive.js - headless driver for the statement-level Python
// debugger (spec/debugging.md 2b, G1). Instantiates a --py-debug module
// with zero imports (exactly what the browser simulator does), drives the
// dbg_ctl control block and the pause/resume exports, and asserts tick
// arithmetic stayed EXACT through pauses. Run by test_py_debug.py:
//
//     node py_debug_drive.js <scenario> <module.wasm>
//
// dbg_ctl layout (py_bridge.c): u32 bp_count; {u32 file,u32 line}[16];
// u32 step_mode; i32 step_depth; u32 paused; u32 cur_file; u32 cur_line;
// i32 cur_depth; u32 cur_task.
const fs = require('fs');

const CTL = {
  bp_count: 0, bp0_file: 4, bp0_line: 8,
  step_mode: 132, step_depth: 136,
  paused: 140, cur_file: 144, cur_line: 148, cur_depth: 152, cur_task: 156,
};
const STEP = { OFF: 0, LINE: 1, OVER: 2, OUT: 3 };

function assert(cond, msg) {
  if (!cond) throw new Error(msg);
}

async function load(path) {
  const { instance } = await WebAssembly.instantiate(fs.readFileSync(path), {});
  const e = instance.exports;
  const view = () => new DataView(e.memory.buffer);
  const ctl = e.wasmplc_dbg_ctl_offset();
  return {
    e,
    rd: (off) => view().getUint32(ctl + off, true),
    wr: (off, v) => view().setUint32(ctl + off, v, true),
    log: () => Buffer.from(e.memory.buffer, e.log_offset(), e.log_len()).toString(),
    enum: () => {
      const n = e.wasmplc_dbg_enum();
      return Buffer.from(e.memory.buffer, e.wasmplc_dbg_enum_offset(), n).toString();
    },
    pi_bit0: () => new Uint8Array(e.memory.buffer, e.pi_offset(), 1)[0] & 1,
  };
}

// Every debug build stops by replay (wasmplc-toolchain/wasmplc-build/PYTHON.md §10a): its stops
// must really have been replays, and every replay must have reached the
// statement it stopped at.
function replayCheck(m, scenario) {
  const stats = m.e.wasmplc_replay_stats;
  if (!stats) return '';
  const [snapshots, replays, diverged] = [stats(0), stats(1), stats(2)];
  assert(replays > 0, `${scenario}: a replay build resumed without replaying`);
  assert(diverged === 0, `${scenario}: ${diverged} replay(s) did not reach their stop`);
  return ` (replay: ${snapshots} snapshots, ${replays} replays, 0 diverged)`;
}

// The G1 exit criterion: breakpoint suspends scan(), read file:line,
// enumerate globals, step lines, resume - the 1 s blink strip stays
// exact, and a later pause sees the exact tick count.
async function blinker(path) {
  const m = await load(path);
  m.e.init();

  m.wr(CTL.bp_count, 1); m.wr(CTL.bp0_file, 0); m.wr(CTL.bp0_line, 6);
  m.e.scan(100000);
  assert(m.rd(CTL.paused) === 1, 'expected paused');
  assert(m.rd(CTL.cur_file) === 0 && m.rd(CTL.cur_line) === 6, 'expected Blink.py:6');
  assert(m.rd(CTL.cur_depth) === 0, 'scan() body is depth 0');

  let g = m.enum();
  assert(/\bticks=0\b/.test(g), `expected ticks=0, got: ${g}`);
  assert(m.pi_bit0() === 0, 'lamp must be 0 before line 6 runs');

  // One line: 6 executes (write-through visible immediately), pause on 7.
  m.wr(CTL.step_mode, STEP.LINE);
  assert(m.e.wasmplc_dbg_resume() === 1, 'step must pause again');
  assert(m.rd(CTL.cur_line) === 7, 'expected line 7');
  assert(m.pi_bit0() === 1, 'line 6 ran: lamp is 1');
  assert(/\bticks=0\b/.test(m.enum()), 'ticks increments on 7, not yet');

  // Step past the last line: the body completes; the armed step then
  // means "pause at the next line executed anywhere" (the next firing),
  // which the host disarms when it wants free running.
  m.wr(CTL.step_mode, STEP.LINE);
  assert(m.e.wasmplc_dbg_resume() === 0, 'body should complete');
  assert(m.rd(CTL.paused) === 0, 'not paused after completion');
  m.wr(CTL.step_mode, STEP.OFF);

  // The interrupted tick completed out-of-band: 39 more scans must give
  // the exact 1 s blink - nothing lost, nothing doubled.
  m.wr(CTL.bp_count, 0);
  let strip = '#';
  for (let i = 0; i < 39; i++) { m.e.scan(100000); strip += m.pi_bit0() ? '#' : '.'; }
  const want = ('#'.repeat(10) + '.'.repeat(10)).repeat(2);
  assert(strip === want, `strip mismatch:\n got ${strip}\nwant ${want}`);

  // The live-globals export (every python build, spec: simulator reads
  // it at its publish cadence): ticks must read exactly 40 here.
  const gn = m.e.wasmplc_py_globals();
  const globals = Buffer.from(m.e.memory.buffer, m.e.wasmplc_py_globals_offset(), gn).toString();
  assert(/Blink\.py:ticks=40\n/.test(globals), `globals wrong: ${globals}`);

  // Pause again at tick 40: the mechanism is reusable and the count exact.
  m.wr(CTL.bp_count, 1); m.wr(CTL.bp0_file, 0); m.wr(CTL.bp0_line, 7);
  m.e.scan(100000);
  assert(m.rd(CTL.paused) === 1 && m.rd(CTL.cur_line) === 7, 'second pause');
  assert(/\bticks=40\b/.test(m.enum()), 'expected ticks=40 at tick 40');
  m.wr(CTL.bp_count, 0);
  assert(m.e.wasmplc_dbg_resume() === 0, 'resume to completion');
  return replayCheck(m, 'blinker');
}

// Composition: a breakpoint INSIDE a callee (depth 1), stepping out of
// it, and - after pause rounds - an uncaught exception still faulting
// cleanly with its traceback (the longjmp path survives pauses).
async function steps(path) {
  const m = await load(path);
  m.e.init();

  // scan #1: bp inside helper() - depth 1, module globals still visible.
  m.wr(CTL.bp_count, 1); m.wr(CTL.bp0_file, 0); m.wr(CTL.bp0_line, 6);
  m.e.scan(10000);
  assert(m.rd(CTL.paused) === 1 && m.rd(CTL.cur_line) === 6, 'expected steps.py:6');
  assert(m.rd(CTL.cur_depth) === 1, `helper frame is depth 1, got ${m.rd(CTL.cur_depth)}`);
  assert(/\bcount=0\b/.test(m.enum()), 'module globals from an inner frame');

  // Step out: next pause must be shallower - back in scan's body, on
  // the line AFTER the call (12).
  m.wr(CTL.bp_count, 0);
  m.wr(CTL.step_depth, m.rd(CTL.cur_depth));
  m.wr(CTL.step_mode, STEP.OUT);
  assert(m.e.wasmplc_dbg_resume() === 1, 'step-out must pause');
  assert(m.rd(CTL.cur_depth) === 0, 'step-out lands at depth 0');
  assert(m.rd(CTL.cur_line) === 12, `expected line 12, got ${m.rd(CTL.cur_line)}`);
  m.wr(CTL.step_mode, STEP.OFF);
  assert(m.e.wasmplc_dbg_resume() === 0, 'run to completion');

  // scan #2 runs free: count 2 -> 6.
  m.e.scan(10000);

  // scan #3 raises uncaught (count == 14): the fault contract survives
  // the pause rounds - a trap at scan end, the traceback in the ring.
  let trapped = false;
  try { m.e.scan(10000); } catch (err) { trapped = true; }
  assert(trapped, 'uncaught raise must trap at scan end');
  const log = m.log();
  assert(/RuntimeError: boom/.test(log), `traceback missing: ${log}`);
  assert(/steps\.py.*13/.test(log), `file+line missing: ${log}`);
  return replayCheck(m, 'steps');
}

const scenarios = { blinker, steps };
(async () => {
  const [scenario, wasm] = process.argv.slice(2);
  if (!scenarios[scenario] || !wasm) {
    console.error('usage: node py_debug_drive.js <blinker|steps> <module.wasm>');
    process.exit(2);
  }
  const note = await scenarios[scenario](wasm);
  console.log(`${scenario}: PASS${note || ''}`);
})().catch((err) => { console.error(err.message || err); process.exit(1); });
