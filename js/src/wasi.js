// The little of WASI a command-line tool asks for (mpy-cross, Aro, clang,
// wasmplc-build): arguments, variables, a working directory "." holding the
// given files, stdout and stderr, and the files and directories it writes,
// renames, lists and removes. Files exist only in memory; the tool reaches
// nothing else on the machine. One call is one fresh instance: run,
// collect, discard.
//
//   const { code, stdout, stderr, out } = runWasi(module, ["main.py"], { "main.py": text });
//
// Tools that hand each other files (a build) share one file system:
// `newFs()`, given to each call as `fs`.

const ESUCCESS = 0;
const EBADF = 8;
const EEXIST = 20;
const ENOTEMPTY = 55;
const ENOENT = 44;
const ENOSYS = 52;
const EINVAL = 28;
const PREOPEN = 3;

/**
 * A file system several calls share: path (no leading "/") -> bytes, the
 * directories, empty ones included, and symbolic links: path -> target.
 * @returns {{ files: Map<string, Uint8Array>, dirs: Set<string>, inodes: Map<string, number>, links: Map<string, string> }}
 */
export function newFs() {
  return { files: new Map(), dirs: new Set([""]), inodes: new Map(), links: new Map() };
}

class Exit {
  constructor(code) {
    this.code = code;
  }
}

/**
 * @param {WebAssembly.Module} module
 * @param {string[]} args without the program name
 * @param {Record<string, string | Uint8Array>} files
 * @param {{ dirs?: string[], links?: Record<string, string>, root?: boolean, fs?: ReturnType<typeof newFs>,
 *   env?: Record<string, string>, name?: string, onOutput?: (text: string) => void,
 *   imports?: (tool: { u8: () => Uint8Array, str: (ptr: number, len: number) => string }) => WebAssembly.Imports }} [how]
 *   dirs: more directories that exist, empty (a checker may look for one it
 *   serves from memory); each file's own directories exist anyway. links:
 *   symbolic links, path -> target (readlink only: nothing follows them). root:
 *   the files are also at "/" (`/zig/lib/...` is `zig/lib/...`), for a tool
 *   given absolute paths. onOutput: what it writes to stdout or stderr, as it
 *   writes it. fs: a file system shared with other calls (the
 *   files are added to it). env: its variables. name: its argv[0].
 *   imports: more import modules, besides WASI's ({ u8, str, exports } =>
 *   modules; exports() is the instance's, once it runs)
 * @returns {{ code: number, stdout: string, stderr: string, out: Record<string, Uint8Array> }}
 *   out: the files it wrote, as they are at its end (one it removed is gone)
 */
export function runWasi(module, args, files, how = {}) {
  const h = host(args, files, how);
  const imports = {
    ...(how.imports ? how.imports({ u8: h.u8, str: h.str, exports: () => instance.exports }) : {}),
    wasi_snapshot_preview1: h.imports,
  };
  const instance = new WebAssembly.Instance(module, imports);
  h.attach(instance.exports.memory);
  let code = 0;
  try {
    instance.exports._start();
  } catch (e) {
    if (e instanceof Exit) code = e.code;
    else return { ...h.result(), code: 1, stderr: h.result().stderr + `\n${e instanceof Error ? e.message : e}` };
  }
  return { ...h.result(), code };
}

/**
 * runWasi for a program of several threads (wasm32-wasip1-threads): it
 * imports its memory, shared, and starts threads with wasi.thread-spawn.
 * Each thread runs in a worker (wasi-thread.js), the first one too; its
 * WASI calls come here, to this thread, which owns the file system and never
 * blocks: the worker waits until the answer is in place.
 *
 * @param {BufferSource | WebAssembly.Module} program the program's bytes
 *   (read for its memory's limits), or compiled, with how.limits
 * @param {string[]} args
 * @param {Record<string, string | Uint8Array>} files
 * @param {Parameters<typeof runWasi>[3] & { limits?: { initial: number, maximum: number },
 *   worker?: () => Worker }} [how] as runWasi's, without imports; limits:
 *   a compiled program's memoryLimits(); worker: makes a browser worker
 *   running wasi-thread.js (a bundler sees `new Worker(new URL(...))` only
 *   where it is written, so a page's own code makes it)
 * @returns {Promise<ReturnType<typeof runWasi>>}
 */
export async function runWasiThreads(program, args, files, how = {}) {
  const compiled = program instanceof WebAssembly.Module;
  const module = compiled ? program : await WebAssembly.compile(program);
  const { initial, maximum } = compiled ? how.limits : memoryLimits(program);
  const memory = new WebAssembly.Memory({ initial, maximum, shared: true });
  const h = host(args, files, how);
  h.attach(memory);
  const nextTid = new Int32Array(new SharedArrayBuffer(4));
  nextTid[0] = 1;
  const spawn = await workers(how.worker);
  const running = new Set();
  return new Promise((resolve) => {
    let done = false;
    const finish = (code, more = "") => {
      if (done) return;
      done = true;
      for (const w of running) w.terminate();
      const r = h.result();
      resolve({ ...r, code, stderr: r.stderr + more });
    };
    const start = (tid, arg) => {
      // [0]: 1 once the answer is in [1]
      const channel = new Int32Array(new SharedArrayBuffer(8));
      const w = spawn(new URL("./wasi-thread.js", import.meta.url), { module, memory, nextTid, channel, tid, arg });
      running.add(w);
      w.onMessage((m) => {
        if (m.call) {
          let r;
          try {
            r = h.imports[m.call](...m.args);
          } catch (e) {
            return finish(e instanceof Exit ? e.code : 1, e instanceof Exit ? "" : `\n${e instanceof Error ? e.message : e}`);
          }
          Atomics.store(channel, 1, r);
          Atomics.store(channel, 0, 1);
          Atomics.notify(channel, 0);
        } else if (m.spawn) {
          start(m.spawn.tid, m.spawn.arg);
        } else if (m.error) {
          finish(1, `\n${m.error}`);
        } else if (m.end) {
          // the first thread's end is the program's; another's is its own
          if (tid === 0) finish(0);
          else running.delete(w), w.terminate();
        }
      });
      w.onError((e) => finish(1, `\n${e?.message ?? e}`));
    };
    start(0);
  });
}

// Workers, in a browser or in Node: (url, data) => a worker given data.
async function workers(make) {
  if (!globalThis.process?.versions?.node) {
    return (url, data) => {
      const w = make ? make() : new Worker(url, { type: "module" });
      w.postMessage(data);
      return { onMessage: (f) => (w.onmessage = (e) => f(e.data)), onError: (f) => (w.onerror = f), terminate: () => w.terminate() };
    };
  }
  const { Worker } = await import("node:worker_threads");
  return (url, data) => {
    const w = new Worker(url);
    w.postMessage(data);
    return { onMessage: (f) => w.on("message", f), onError: (f) => w.on("error", f), terminate: () => w.terminate() };
  };
}

/**
 * The limits of the memory a program imports, in pages, from its import
 * section (a WebAssembly.Module doesn't tell them).
 * @param {BufferSource} bytes the program
 * @returns {{ initial: number, maximum: number }}
 */
export function memoryLimits(bytes) {
  const b = new Uint8Array(ArrayBuffer.isView(bytes) ? bytes.buffer : bytes, bytes.byteOffset ?? 0, bytes.byteLength);
  let p = 8;
  const leb = () => {
    let v = 0, shift = 0, x;
    do {
      x = b[p++];
      v += (x & 0x7f) * 2 ** shift;
      shift += 7;
    } while (x & 0x80);
    return v;
  };
  const limits = () => {
    const flags = b[p++];
    const initial = leb();
    return { initial, maximum: flags & 1 ? leb() : 65536 };
  };
  while (p < b.length) {
    const id = b[p++];
    const size = leb();
    const end = p + size;
    if (id === 2) {
      for (let n = leb(); n > 0; n--) {
        for (let names = 0; names < 2; names++) {
          // module, name (p += leb() would read p before leb moves it)
          const len = leb();
          p += len;
        }
        const kind = b[p++];
        if (kind === 0) leb();
        else if (kind === 1) (p++, limits());
        else if (kind === 2) return limits();
        else if (kind === 3) p += 2;
        else if (kind === 4) (p++, leb());
      }
    }
    p = end;
  }
  throw new Error("the program imports no memory");
}

// A program's WASI: its functions over its memory (attach), and what it
// wrote (result). The memory may be a thread's shared one, used here from
// another thread (runWasiThreads).
function host(args, files, { dirs = [], links = {}, root = false, fs = newFs(), env = {}, name = "checker", onOutput } = {}) {
  const enc = new TextEncoder();
  const dec = new TextDecoder();
  // A path relative to the root, without "." or ".." parts ("." is "").
  const clean = (p) => {
    const parts = [];
    for (const part of p.split("/")) {
      if (part === "" || part === ".") continue;
      if (part === "..") parts.pop();
      else parts.push(part);
    }
    return parts.join("/");
  };
  const store = fs.files;
  for (const [k, v] of Object.entries(files)) store.set(clean(k), typeof v === "string" ? enc.encode(v) : v);
  const out = {};
  const directories = fs.dirs;
  const parents = (p) => {
    const parts = clean(p).split("/");
    for (let i = 1; i < parts.length; i++) directories.add(parts.slice(0, i).join("/"));
  };
  fs.links ??= new Map();
  for (const [k, v] of Object.entries(links)) fs.links.set(clean(k), v);
  for (const p of [...Object.keys(files), ...Object.keys(links), ...dirs.map((d) => d + "/x")]) parents(p);
  // Each path its own inode number: clang tells files apart by it.
  const inodes = fs.inodes;
  const ino = (path) => BigInt(inodes.get(path) ?? (inodes.set(path, inodes.size + 1), inodes.size));
  let stdout = "";
  let stderr = "";
  const fds = new Map();
  let nextFd = PREOPEN + 1;
  let memory;
  // Views are made afresh for every call: the memory may have grown.
  const u8 = () => new Uint8Array(memory.buffer);
  const dv = () => new DataView(memory.buffer);
  const argv = [name, ...args].map((a) => enc.encode(a + "\0"));
  const environ = Object.entries(env).map(([k, v]) => enc.encode(`${k}=${v}\0`));
  // a copy: browsers decode no view of shared memory
  const str = (ptr, len) => dec.decode(u8().slice(ptr, ptr + len));
  const iovs = (ptr, n) =>
    Array.from({ length: n }, (_, i) => [dv().getUint32(ptr + i * 8, true), dv().getUint32(ptr + i * 8 + 4, true)]);

  const wasi = {
    args_sizes_get(countPtr, sizePtr) {
      dv().setUint32(countPtr, argv.length, true);
      dv().setUint32(sizePtr, argv.reduce((n, a) => n + a.length, 0), true);
      return ESUCCESS;
    },
    args_get(argvPtr, bufPtr) {
      for (const [i, a] of argv.entries()) {
        dv().setUint32(argvPtr + i * 4, bufPtr, true);
        u8().set(a, bufPtr);
        bufPtr += a.length;
      }
      return ESUCCESS;
    },
    environ_sizes_get(countPtr, sizePtr) {
      dv().setUint32(countPtr, environ.length, true);
      dv().setUint32(sizePtr, environ.reduce((n, e) => n + e.length, 0), true);
      return ESUCCESS;
    },
    environ_get(environPtr, bufPtr) {
      for (const [i, e] of environ.entries()) {
        dv().setUint32(environPtr + i * 4, bufPtr, true);
        u8().set(e, bufPtr);
        bufPtr += e.length;
      }
      return ESUCCESS;
    },
    fd_prestat_get(fd, ptr) {
      if (fd !== PREOPEN) return EBADF;
      dv().setUint8(ptr, 0); // a directory
      dv().setUint32(ptr + 4, 1, true); // named "." or "/"
      return ESUCCESS;
    },
    fd_prestat_dir_name(fd, ptr) {
      if (fd !== PREOPEN) return EBADF;
      u8()[ptr] = root ? 47 : 46; // "/" or "."
      return ESUCCESS;
    },
    fd_fdstat_get(fd, ptr) {
      if (fd > PREOPEN && !fds.has(fd)) return EBADF;
      const filetype = fd <= 2 ? 2 : fd === PREOPEN ? 3 : 4; // character device, directory, file
      u8().fill(0, ptr, ptr + 24);
      dv().setUint8(ptr, filetype);
      dv().setBigUint64(ptr + 8, 0xffffffffffffffffn, true); // every right
      dv().setBigUint64(ptr + 16, 0xffffffffffffffffn, true);
      return ESUCCESS;
    },
    path_open(dirfd, _flags, pathPtr, pathLen, oflags, _rightsBase, _rightsInheriting, _fdflags, fdPtr) {
      if (dirfd !== PREOPEN) return EBADF;
      const path = clean(str(pathPtr, pathLen));
      const create = (oflags & 1) !== 0;
      const truncate = (oflags & 8) !== 0;
      const data = store.get(path);
      if (!data && directories.has(path)) {
        // a directory, opened to be read from (clang's header search)
        const fd = nextFd++;
        fds.set(fd, { path, data: new Uint8Array(0), size: 0, pos: 0, write: false, dir: true });
        dv().setUint32(fdPtr, fd, true);
        return ESUCCESS;
      }
      if (!data && !create) return ENOENT;
      if (data && create && (oflags & 4) !== 0) return EEXIST;
      const fd = nextFd++;
      const fresh = !data || truncate;
      const bytes = fresh ? new Uint8Array(0) : data;
      if (fresh) {
        // there from now, as on a disk: seen by stat, rename and readdir
        store.set(path, bytes);
        parents(path);
      }
      // data may be longer than the file: it grows by doubling
      fds.set(fd, { path, data: bytes, size: bytes.length, pos: 0, write: fresh });
      dv().setUint32(fdPtr, fd, true);
      return ESUCCESS;
    },
    path_filestat_get(dirfd, _flags, pathPtr, pathLen, ptr) {
      if (dirfd !== PREOPEN) return EBADF;
      const path = clean(str(pathPtr, pathLen));
      const data = store.get(path);
      if (!data && !directories.has(path)) return ENOENT;
      u8().fill(0, ptr, ptr + 64);
      dv().setBigUint64(ptr + 8, ino(path), true);
      dv().setUint8(ptr + 16, data ? 4 : 3); // a regular file, a directory
      dv().setBigUint64(ptr + 32, BigInt(data ? data.length : 0), true);
      return ESUCCESS;
    },
    fd_filestat_get(fd, ptr) {
      const f = fds.get(fd);
      if (!f) return EBADF;
      u8().fill(0, ptr, ptr + 64);
      dv().setBigUint64(ptr + 8, ino(f.path), true);
      dv().setUint8(ptr + 16, f.dir ? 3 : 4); // a directory, a regular file
      dv().setBigUint64(ptr + 32, BigInt(f.size), true);
      return ESUCCESS;
    },
    fd_filestat_set_size(fd, size) {
      const f = fds.get(fd);
      if (!f) return EBADF;
      const resized = new Uint8Array(Number(size));
      resized.set(f.data.subarray(0, Math.min(f.size, resized.length)));
      f.data = resized;
      f.size = resized.length;
      f.write = true;
      return ESUCCESS;
    },
    path_rename(fromDir, fromPtr, fromLen, toDir, toPtr, toLen) {
      if (fromDir !== PREOPEN || toDir !== PREOPEN) return EBADF;
      const from = clean(str(fromPtr, fromLen));
      const to = clean(str(toPtr, toLen));
      // A file still open (tempfile's persist renames before it closes):
      // what was written so far goes with it, and so does the rest.
      const open = [...fds.values()].filter((f) => f.path === from && !f.dir);
      for (const f of open) if (f.write) store.set(from, f.data.slice(0, f.size));
      const data = store.get(from);
      if (!data) return ENOENT;
      store.delete(from);
      store.set(to, data);
      parents(to);
      for (const f of open) f.path = to;
      if (from in out) {
        delete out[from];
      }
      out[to] = data;
      return ESUCCESS;
    },
    // The links given; anything else that exists is not one.
    path_readlink(dirfd, pathPtr, pathLen, buf, bufLen, usedPtr) {
      if (dirfd !== PREOPEN) return EBADF;
      const path = clean(str(pathPtr, pathLen));
      const target = fs.links.get(path);
      if (target === undefined) return store.has(path) || directories.has(path) ? EINVAL : ENOENT;
      const bytes = enc.encode(target).subarray(0, bufLen);
      u8().set(bytes, buf);
      dv().setUint32(usedPtr, bytes.length, true);
      return ESUCCESS;
    },
    path_unlink_file(dirfd, pathPtr, pathLen) {
      if (dirfd !== PREOPEN) return EBADF;
      const path = clean(str(pathPtr, pathLen));
      if (!store.delete(path)) return ENOENT;
      delete out[path];
      // still open: its writes go nowhere
      for (const f of fds.values()) if (f.path === path) f.path = null;
      return ESUCCESS;
    },
    path_create_directory(dirfd, pathPtr, pathLen) {
      if (dirfd !== PREOPEN) return EBADF;
      const path = clean(str(pathPtr, pathLen));
      if (directories.has(path) || store.has(path)) return EEXIST;
      parents(path + "/x");
      return ESUCCESS;
    },
    path_remove_directory(dirfd, pathPtr, pathLen) {
      if (dirfd !== PREOPEN) return EBADF;
      const path = clean(str(pathPtr, pathLen));
      if (!directories.has(path)) return ENOENT;
      const inside = path + "/";
      if ([...store.keys(), ...directories].some((p) => p.startsWith(inside))) return ENOTEMPTY;
      directories.delete(path);
      return ESUCCESS;
    },
    fd_readdir(fd, buf, bufLen, cookie, usedPtr) {
      const f = fd === PREOPEN ? { path: "", dir: true } : fds.get(fd);
      if (!f || !f.dir) return EBADF;
      // its entries, in a stable order: a cookie is an index into them
      const inside = f.path ? f.path + "/" : "";
      const names = new Map();
      for (const p of store.keys()) if (p.startsWith(inside) && !p.slice(inside.length).includes("/")) names.set(p.slice(inside.length), 4);
      for (const p of directories) if (p && p.startsWith(inside) && !p.slice(inside.length).includes("/")) names.set(p.slice(inside.length), 3);
      const entries = [...names].sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0));
      let used = 0;
      for (let i = Number(cookie); i < entries.length && used < bufLen; i++) {
        const [entry, type] = entries[i];
        const bytes = enc.encode(entry);
        const head = new Uint8Array(24);
        const hv = new DataView(head.buffer);
        hv.setBigUint64(0, BigInt(i + 1), true);
        hv.setBigUint64(8, ino(inside + entry), true);
        hv.setUint32(16, bytes.length, true);
        hv.setUint8(20, type);
        const whole = new Uint8Array(24 + bytes.length);
        whole.set(head);
        whole.set(bytes, 24);
        const n = Math.min(whole.length, bufLen - used);
        u8().set(whole.subarray(0, n), buf + used);
        used += n;
      }
      dv().setUint32(usedPtr, used, true);
      return ESUCCESS;
    },
    fd_sync() {
      return ESUCCESS;
    },
    fd_fdstat_set_flags() {
      return ESUCCESS;
    },
    sched_yield() {
      return ESUCCESS;
    },
    // Every subscription is due at once: a sleep here is no sleep (the host
    // thread can't block), and there is nothing else to wait for.
    poll_oneoff(inPtr, outPtr, n, countPtr) {
      for (let i = 0; i < n; i++) {
        const sub = inPtr + i * 48;
        const ev = outPtr + i * 32;
        u8().fill(0, ev, ev + 32);
        dv().setBigUint64(ev, dv().getBigUint64(sub, true), true); // userdata
        dv().setUint8(ev + 10, dv().getUint8(sub + 8)); // its type
      }
      dv().setUint32(countPtr, n, true);
      return ESUCCESS;
    },
    fd_read(fd, iovPtr, n, readPtr) {
      const f = fds.get(fd);
      if (!f) {
        if (fd !== 0) return EBADF;
        dv().setUint32(readPtr, 0, true); // stdin is empty
        return ESUCCESS;
      }
      let total = 0;
      for (const [buf, len] of iovs(iovPtr, n)) {
        const chunk = f.data.subarray(f.pos, Math.min(f.pos + len, f.size));
        u8().set(chunk, buf);
        f.pos += chunk.length;
        total += chunk.length;
        if (chunk.length < len) break;
      }
      dv().setUint32(readPtr, total, true);
      return ESUCCESS;
    },
    fd_pread(fd, iovPtr, n, offset, readPtr) {
      const f = fds.get(fd);
      if (!f) return EBADF;
      const pos = f.pos;
      f.pos = Number(offset);
      const r = wasi.fd_read(fd, iovPtr, n, readPtr);
      f.pos = pos;
      return r;
    },
    fd_write(fd, iovPtr, n, writtenPtr) {
      let total = 0;
      for (const [buf, len] of iovs(iovPtr, n)) {
        const bytes = u8().slice(buf, buf + len);
        if (fd === 1 || fd === 2) {
          const text = dec.decode(bytes);
          if (fd === 1) stdout += text;
          else stderr += text;
          onOutput?.(text);
        }
        else {
          const f = fds.get(fd);
          if (!f) return EBADF;
          if (f.pos + len > f.data.length) {
            // doubling, so a big file written in small pieces stays linear
            const grown = new Uint8Array(Math.max(f.pos + len, f.data.length * 2));
            grown.set(f.data.subarray(0, f.size));
            f.data = grown;
          }
          f.data.set(bytes, f.pos);
          f.pos += len;
          f.size = Math.max(f.size, f.pos);
          f.write = true;
        }
        total += len;
      }
      dv().setUint32(writtenPtr, total, true);
      return ESUCCESS;
    },
    fd_pwrite(fd, iovPtr, n, offset, writtenPtr) {
      const f = fds.get(fd);
      if (!f) return fd === 1 || fd === 2 ? wasi.fd_write(fd, iovPtr, n, writtenPtr) : EBADF;
      const pos = f.pos;
      f.pos = Number(offset);
      const r = wasi.fd_write(fd, iovPtr, n, writtenPtr);
      f.pos = pos;
      return r;
    },
    fd_seek(fd, offset, whence, newPtr) {
      const f = fds.get(fd);
      if (!f) return EBADF;
      const base = whence === 0 ? 0 : whence === 1 ? f.pos : f.size;
      f.pos = base + Number(offset);
      dv().setBigUint64(newPtr, BigInt(f.pos), true);
      return ESUCCESS;
    },
    fd_close(fd) {
      const f = fds.get(fd);
      if (!f) return EBADF;
      if (f.write && f.path !== null) {
        const data = f.size === f.data.length ? f.data : f.data.slice(0, f.size);
        store.set(f.path, data);
        parents(f.path);
        out[f.path] = data;
      }
      fds.delete(fd);
      return ESUCCESS;
    },
    clock_time_get(_id, _precision, ptr) {
      dv().setBigUint64(ptr, BigInt(Date.now()) * 1000000n, true);
      return ESUCCESS;
    },
    random_get(ptr, len) {
      // browsers refuse shared memory here: fill a copy (64 KiB at most a call)
      for (let at = 0; at < len; at += 65536) {
        const part = new Uint8Array(Math.min(65536, len - at));
        crypto.getRandomValues(part);
        u8().set(part, ptr + at);
      }
      return ESUCCESS;
    },
    proc_exit(code) {
      throw new Exit(code);
    },
  };
  const imports = new Proxy(wasi, {
    get: (t, name) => {
      const f = t[name] ?? (() => ENOSYS);
      if (!globalThis.process?.env?.WASI_TRACE) return f;
      return (...a) => {
        const r = f(...a);
        console.error(`wasi ${String(name)}(${a.join(", ")}) = ${r}`);
        return r;
      };
    },
  });
  return {
    imports,
    u8,
    str,
    attach: (m) => (memory = m),
    result: () => ({ stdout, stderr, out }),
  };
}
