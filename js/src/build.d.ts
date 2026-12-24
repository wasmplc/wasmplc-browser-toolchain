/** A file system in memory; paths without a leading "/". */
export interface Fs {
  files: Map<string, Uint8Array>;
  dirs: Set<string>;
}

export interface Tools {
  build: WebAssembly.Module;
  cc: WebAssembly.Module;
  iecf: WebAssembly.Module;
  mpyCross?: WebAssembly.Module;
  /** binaryen.js's default export, or the command itself as wasmOpt */
  binaryen?: unknown;
  wasmOpt?: WebAssembly.Module;
  wamrc?: WebAssembly.Module;
}

export function newFs(): Fs;
export function addTree(fs: Fs, dir: string, files: Record<string, Uint8Array | string>): void;
export function addPack(fs: Fs, bytes: Uint8Array): void;
export function build(
  tools: Tools,
  fs: Fs,
  args: string[],
  how?: { env?: Record<string, string>; log?: (line: string) => void; onOutput?: (text: string) => void }
): { code: number; stdout: string; stderr: string };
