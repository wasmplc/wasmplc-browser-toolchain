// The little of WASI a command-line checker asks for (mpy-cross, Aro):
// arguments, a working directory "." holding the given files, stdout and
// stderr. Files exist only in memory; the checker reaches nothing else on
// the machine. One call is one fresh instance: run, collect, discard.
//
//   const { code, stdout, stderr, out } = runWasi(module, ["main.py"], { "main.py": text });

const ESUCCESS = 0;
const EBADF = 8;
const ENOENT = 44;
const ENOSYS = 52;
const PREOPEN = 3;

class Exit {
  constructor(code) {
    this.code = code;
  }
}

/**
 * @param {WebAssembly.Module} module
 * @param {string[]} args without the program name
 * @param {Record<string, string | Uint8Array>} files
 * @param {{ dirs?: string[] }} [how] more directories that exist, empty
 *   (a checker may look for one it serves from memory); each file's own
 *   directories exist anyway
 */
export function runWasi(module, args, files, { dirs = [] } = {}) {
  const enc = new TextEncoder();
  const dec = new TextDecoder();
  const store = new Map(Object.entries(files).map(([k, v]) => [k, typeof v === "string" ? enc.encode(v) : v]));
  const out = {};
  const clean = (p) => p.replace(/^(\.?\/)+/, "").replace(/\/+$/, "");
  const directories = new Set([""]);
  for (const p of [...store.keys(), ...dirs.map((d) => d + "/x")]) {
    const parts = clean(p).split("/");
    for (let i = 1; i < parts.length; i++) directories.add(parts.slice(0, i).join("/"));
  }
  // Each path its own inode number: clang tells files apart by it.
  const inodes = new Map();
  const ino = (path) => BigInt(inodes.get(path) ?? (inodes.set(path, inodes.size + 1), inodes.size));
  let stdout = "";
  let stderr = "";
  const fds = new Map();
  let nextFd = PREOPEN + 1;
  let memory;
  // Views are made afresh for every call: the memory may have grown.
  const u8 = () => new Uint8Array(memory.buffer);
  const dv = () => new DataView(memory.buffer);
  const argv = ["checker", ...args].map((a) => enc.encode(a + "\0"));
  const str = (ptr, len) => dec.decode(u8().subarray(ptr, ptr + len));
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
      dv().setUint32(countPtr, 0, true);
      dv().setUint32(sizePtr, 0, true);
      return ESUCCESS;
    },
    environ_get() {
      return ESUCCESS;
    },
    fd_prestat_get(fd, ptr) {
      if (fd !== PREOPEN) return EBADF;
      dv().setUint8(ptr, 0); // a directory
      dv().setUint32(ptr + 4, 1, true); // named "."
      return ESUCCESS;
    },
    fd_prestat_dir_name(fd, ptr) {
      if (fd !== PREOPEN) return EBADF;
      u8()[ptr] = 46; // "."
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
      const data = store.get(path);
      if (!data && !create) return ENOENT;
      const fd = nextFd++;
      fds.set(fd, { path, data: create ? new Uint8Array(0) : data, pos: 0, write: create });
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
      dv().setUint8(ptr + 16, 4); // a regular file
      dv().setBigUint64(ptr + 32, BigInt(f.data.length), true);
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
        const chunk = f.data.subarray(f.pos, f.pos + len);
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
        if (fd === 1) stdout += dec.decode(bytes);
        else if (fd === 2) stderr += dec.decode(bytes);
        else {
          const f = fds.get(fd);
          if (!f) return EBADF;
          const grown = new Uint8Array(Math.max(f.data.length, f.pos + len));
          grown.set(f.data);
          grown.set(bytes, f.pos);
          f.data = grown;
          f.pos += len;
        }
        total += len;
      }
      dv().setUint32(writtenPtr, total, true);
      return ESUCCESS;
    },
    fd_pwrite(fd, iovPtr, n, _offset, writtenPtr) {
      // stdout and stderr only: a checker writes no files in place
      return fd === 1 || fd === 2 ? wasi.fd_write(fd, iovPtr, n, writtenPtr) : ENOSYS;
    },
    fd_seek(fd, offset, whence, newPtr) {
      const f = fds.get(fd);
      if (!f) return EBADF;
      const base = whence === 0 ? 0 : whence === 1 ? f.pos : f.data.length;
      f.pos = base + Number(offset);
      dv().setBigUint64(newPtr, BigInt(f.pos), true);
      return ESUCCESS;
    },
    fd_close(fd) {
      const f = fds.get(fd);
      if (!f) return EBADF;
      if (f.write) out[f.path] = f.data;
      fds.delete(fd);
      return ESUCCESS;
    },
    clock_time_get(_id, _precision, ptr) {
      dv().setBigUint64(ptr, BigInt(Date.now()) * 1000000n, true);
      return ESUCCESS;
    },
    random_get(ptr, len) {
      crypto.getRandomValues(u8().subarray(ptr, ptr + len));
      return ESUCCESS;
    },
    proc_exit(code) {
      throw new Exit(code);
    },
  };
  const imports = {
    wasi_snapshot_preview1: new Proxy(wasi, { get: (t, name) => t[name] ?? (() => ENOSYS) }),
  };
  const instance = new WebAssembly.Instance(module, imports);
  memory = instance.exports.memory;
  let code = 0;
  try {
    instance.exports._start();
  } catch (e) {
    if (e instanceof Exit) code = e.code;
    else return { code: 1, stdout, stderr: stderr + `\n${e instanceof Error ? e.message : e}`, out };
  }
  return { code, stdout, stderr, out };
}
