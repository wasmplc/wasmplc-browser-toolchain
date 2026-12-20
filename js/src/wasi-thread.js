// One thread of a program runWasiThreads runs (wasi.js): its instance on the
// shared memory, started at _start (the first thread) or wasi_thread_start.
// Its WASI calls go to the thread that started it, which owns the file
// system; this one waits for each answer.
function run({ module, memory, nextTid, channel, tid, arg }, post) {
  const call =
    (name) =>
    (...args) => {
      Atomics.store(channel, 0, 0);
      post({ call: name, args });
      Atomics.wait(channel, 0, 0);
      return Atomics.load(channel, 1);
    };
  const instance = new WebAssembly.Instance(module, {
    env: { memory },
    wasi_snapshot_preview1: new Proxy({}, { get: (_, name) => call(name) }),
    wasi: {
      "thread-spawn": (arg) => {
        const t = Atomics.add(nextTid, 0, 1);
        post({ spawn: { tid: t, arg } });
        return t;
      },
    },
  });
  try {
    if (tid === 0) instance.exports._start();
    else instance.exports.wasi_thread_start(tid, arg);
    post({ end: true });
  } catch (e) {
    post({ error: e instanceof Error ? e.message : String(e) });
  }
}

if (globalThis.process?.versions?.node) {
  const { parentPort } = await import("node:worker_threads");
  parentPort.once("message", (data) => run(data, (m) => parentPort.postMessage(m)));
} else {
  self.onmessage = (e) => {
    self.onmessage = null;
    run(e.data, (m) => self.postMessage(m));
  };
}
